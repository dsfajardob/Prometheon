import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Session } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { CardDetailDrawer, forgetCardDetailTab } from './CardDetailDrawer';
import type { CardDetailTab } from './CardDetailDrawer';
import { forgetCardDrafts } from './CardPanelAbout';
import { getCardPeek, requestPeekFocus, resetCardPeek, setPeekActions, setPeekOrder, showInPeek } from './cardPeek';
import { BOARD_CARD_ID_ATTR } from './board/useBoardKeys';

const S = 'ses_peek';
const SESSION: Session = makeSession({
  id: S,
  turns: [makeTurn({ id: 'trn_1', session_id: S, agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Developer' })] })],
  cards: [
    makeCard({ id: 'crd_1', session_id: S, code: 'K-1', column: 'Backlog', chosen_for_round: true }),
    makeCard({ id: 'crd_2', session_id: S, code: 'K-2', column: 'InProgress', assigned_agent_name: 'Developer' }),
    makeCard({ id: 'crd_3', session_id: S, code: 'K-3', column: 'HumanReview' }),
  ],
});

/** The session page's panel, with the Board's cards to give the focus back to. */
function Page(props: { readonly start: string | null; readonly ordered?: boolean; readonly initialTab?: CardDetailTab; readonly opened?: string[] }): ReactElement {
  const [open, setOpen] = useState<string | null>(props.start);
  const card = SESSION.cards.find((c) => c.id === open);
  return (
    <>
      {SESSION.cards.map((c) => <div key={c.id} tabIndex={-1} data-testid={`board-card-${c.code}`} {...{ [BOARD_CARD_ID_ATTR]: c.id }}>{c.code}</div>)}
      {card === undefined ? null : (
        <CardDetailDrawer
          key={card.id} session={SESSION} card={card} client={null} artifactsClient={null} invocations={[]} onInspectInvocation={vi.fn()}
          onClose={() => { setOpen(null); }}
          {...(props.initialTab === undefined ? {} : { initialTab: props.initialTab })}
          {...(props.ordered === false ? {} : { onOpenCard: (id: string) => { props.opened?.push(id); setOpen(id); } })}
        />
      )}
      <button type="button" data-testid="reopen" onClick={() => { setOpen('crd_2'); }}>Open K-2</button>
    </>
  );
}

const drawer = (): HTMLElement => screen.getByTestId('card-detail-drawer');

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
  useSessionStore.setState({ gates: [] });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
  resetCardPeek();
  forgetCardDetailTab();
  forgetCardDrafts();
});

describe('the peek store (W8-BOARD §5.9)', () => {
  it('holds the open card until its panel lets go, and a remount hands over cleanly', () => {
    const closeA = vi.fn();
    const closeB = vi.fn();
    const releaseA = showInPeek('crd_1', closeA);
    const releaseB = showInPeek('crd_2', closeB);
    releaseA();
    expect(getCardPeek().openCardId).toBe('crd_2');
    getCardPeek().close?.();
    expect(closeB).toHaveBeenCalledOnce();
    releaseB();
    expect([getCardPeek().openCardId, getCardPeek().close]).toEqual([null, null]);
    setPeekOrder(['crd_1', 'crd_2']);
    const before = getCardPeek();
    setPeekOrder(['crd_1', 'crd_2']);
    expect(getCardPeek()).toBe(before);
  });
});

describe('the card panel as a peek', () => {
  it('tells the store which card it shows, moves the Board cursor to it, and clears the store when it closes', () => {
    render(<Page start="crd_2" />);
    expect(getCardPeek().openCardId).toBe('crd_2');
    expect(useSessionStore.getState().boardCardFocus[S]).toBe('K-2');
    act(() => { getCardPeek().close?.(); });
    expect(screen.queryByTestId('card-detail-drawer')).toBeNull();
    expect(getCardPeek().openCardId).toBeNull();
  });

  it('remembers the chosen tab across cards; initialTab still wins', () => {
    const { unmount } = render(<Page start="crd_1" />);
    fireEvent.click(within(drawer()).getByTestId('card-detail-tab-review'));
    unmount();
    render(<Page start="crd_2" />);
    expect(within(drawer()).getByTestId('card-detail-tab-review').getAttribute('aria-selected')).toBe('true');
    cleanup();
    render(<Page start="crd_3" initialTab="invocations" />);
    expect(within(drawer()).getByTestId('card-detail-tab-invocations').getAttribute('aria-selected')).toBe('true');
  });

  it('walks the Board’s order with previous and next, says the place, and keeps the focus on the button', () => {
    setPeekOrder(['crd_1', 'crd_2', 'crd_3']);
    const opened: string[] = [];
    render(<Page start="crd_2" opened={opened} />);
    expect(within(drawer()).getByTestId('card-detail-position').textContent).toBe('2 of 3');
    const next = within(drawer()).getByTestId('card-detail-next');
    next.focus();
    fireEvent.click(next);
    expect(opened).toEqual(['crd_3']);
    expect(within(drawer()).getByTestId('card-detail-position').textContent).toBe('3 of 3');
    // At the end next is off; the focus stays in the panel, on previous.
    expect(within(drawer()).getByTestId('card-detail-next').hasAttribute('disabled')).toBe(true);
    expect(document.activeElement).toBe(within(drawer()).getByTestId('card-detail-prev'));
    fireEvent.click(within(drawer()).getByTestId('card-detail-prev'));
    fireEvent.click(within(drawer()).getByTestId('card-detail-prev'));
    expect(opened).toEqual(['crd_3', 'crd_2', 'crd_1']);
    expect(within(drawer()).getByTestId('card-detail-prev').hasAttribute('disabled')).toBe(true);
  });

  it('shows no previous/next without an order, or from a view that gives none', () => {
    render(<Page start="crd_2" />);
    expect(within(drawer()).queryByTestId('card-detail-next')).toBeNull();
    expect(within(drawer()).queryByTestId('card-detail-position')).toBeNull();
    cleanup();
    setPeekOrder(['crd_1', 'crd_2']);
    render(<Page start="crd_2" ordered={false} />);
    expect(within(drawer()).queryByTestId('card-detail-prev')).toBeNull();
  });

  it('takes the focus into its open tab when the Board asks (Enter), and gives it back to the card on close', () => {
    requestPeekFocus('crd_2');
    render(<Page start="crd_2" />);
    expect(document.activeElement).toBe(within(drawer()).getByTestId('card-detail-tab-timeline'));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(screen.queryByTestId('card-detail-drawer')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('board-card-K-2'));
    // Asked while it is open, it takes the focus too.
    fireEvent.click(screen.getByTestId('reopen'));
    act(() => { requestPeekFocus('crd_2'); });
    expect(document.activeElement).toBe(within(drawer()).getByTestId('card-detail-tab-timeline'));
  });

  it('lists the card’s actions in its own … menu while the Board gives them, without Open', () => {
    const onAction = vi.fn();
    render(<Page start="crd_2" />);
    expect(within(drawer()).queryByTestId('card-detail-menu')).toBeNull();
    act(() => {
      setPeekActions((cardId) => ({
        items: [{ id: 'return_to_backlog', group: 'move', label: 'Return to the Backlog…', keys: ['B'], testId: `board-return-${cardId}` }],
        onAction: (id) => { onAction(id, cardId); },
      }));
    });
    fireEvent.click(within(drawer()).getByTestId('card-detail-menu'));
    const item = screen.getByTestId('board-return-crd_2');
    expect(item.textContent).toBe('Return to the Backlog…B');
    fireEvent.click(item);
    expect(onAction.mock.calls).toEqual([['return_to_backlog', 'crd_2']]);
  });

  it('draws the stage as its glyph and name, and the owner with a face, in the meta line', () => {
    render(<Page start="crd_2" />);
    const column = within(drawer()).getByTestId('card-panel-column');
    expect(column.textContent).toBe('In progress');
    expect(within(column).getByTestId('card-panel-column-glyph').getAttribute('data-shape')).toBe('quarter');
    expect(within(drawer()).getByTestId('card-panel-owner').textContent).toContain('Developer');
    cleanup();
    render(<Page start="crd_1" />);
    // A Backlog card chosen for the round is a plain ring.
    expect(within(drawer()).getByTestId('card-panel-column-glyph').getAttribute('data-shape')).toBe('ring');
  });
});

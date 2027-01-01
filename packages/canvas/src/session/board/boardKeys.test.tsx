import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardId } from '@prometheon/contracts';
import { KEYBOARD_PREFS_STORAGE_KEY, useSessionStore } from '@prometheon/domain';
import { getCardPeek, resetCardPeek, showInPeek, watchPeekFocus } from '../cardPeek';
import { useAppShortcuts } from '../../search/appShortcuts';
import { BOARD_CARD_ID_ATTR, useBoardKeys } from './useBoardKeys';
import type { BoardNavColumns } from './boardNav';
import type { CardActionId, CardActionItem } from './types';

// Backlog b1 b2 · In progress p1 · To test (empty) · Human review r1
const COLUMNS: BoardNavColumns = [['b1', 'b2'], ['p1'], [], ['r1']];

const item = (id: CardActionId, keys?: readonly string[]): CardActionItem => ({
  id, group: 'edit', label: id, testId: `item-${id}`, ...(keys === undefined ? {} : { keys }),
});
/** Backlog cards offer Edit and the tick; In progress offers Return and its changes; Human review nothing keyed. */
const ACTIONS: Readonly<Record<string, readonly CardActionItem[]>> = {
  b1: [item('open', ['Enter']), item('edit', ['E']), item('choose', ['X']), item('copy_key')],
  b2: [item('open', ['Enter']), item('edit', ['E']), { ...item('choose', ['X']), disabled: true }],
  p1: [item('open', ['Enter']), item('view_changes', ['D']), item('return_to_backlog', ['B'])],
  r1: [item('open', ['Enter']), item('copy_key')],
};

type Call = readonly [string, ...unknown[]];

/** A panel that tells the peek store which card it shows, and takes the focus when asked. */
function FakePanel(props: { readonly cardId: string; readonly onClose: () => void }): ReactElement {
  const { cardId, onClose } = props;
  useEffect(() => showInPeek(cardId, onClose), [cardId, onClose]);
  useEffect(() => watchPeekFocus(cardId, () => { document.querySelector<HTMLElement>('[data-testid="panel-tab"]')?.focus(); }), [cardId]);
  return <aside data-part="drawer" data-testid="panel" data-card={cardId}><button type="button" data-testid="panel-tab">Timeline</button></aside>;
}

interface HarnessProps {
  readonly calls: Call[];
  readonly hovered?: CardId | null;
  readonly enabled?: boolean;
  readonly withActions?: boolean;
  readonly start?: CardId | null;
}

function Board(props: HarnessProps): ReactElement {
  const { calls } = props;
  const [cursor, setCursor] = useState<CardId | null>(props.start ?? null);
  const [open, setOpen] = useState<CardId | null>(null);
  useBoardKeys({
    columns: COLUMNS,
    cursorId: cursor,
    hoveredId: () => props.hovered ?? null,
    onCursor: (id) => { calls.push(['cursor', id]); setCursor(id); },
    onOpen: (id, focusPanel) => { calls.push(['open', id, focusPanel]); setOpen(id); },
    onAction: (id, cardId) => { calls.push(['action', id, cardId]); },
    onMenu: (cardId) => { calls.push(['menu', cardId]); },
    onNewCard: () => { calls.push(['new']); },
    onFilter: () => { calls.push(['filter']); },
    onClearFilters: () => { calls.push(['clear-filters']); },
    onDisplay: () => { calls.push(['display']); },
    enabled: props.enabled ?? true,
    ...(props.withActions === false ? {} : { actionsOf: (id: CardId) => ACTIONS[id] ?? [] }),
  });
  return (
    <div>
      <input aria-label="Search the cards" />
      <button type="button" data-testid="toolbar-button">Display</button>
      {COLUMNS.map((cards, i) => (
        <div key={String(i)} role="list">
          {cards.map((id) => (
            <div key={id} role="listitem" tabIndex={id === cursor ? 0 : -1} data-testid={`card-${id}`} {...{ [BOARD_CARD_ID_ATTR]: id }}>{id}</div>
          ))}
        </div>
      ))}
      {open === null ? null : <FakePanel cardId={open} onClose={() => { calls.push(['close']); setOpen(null); }} />}
    </div>
  );
}

/** A key pressed where the focus is (the page when nothing has it). */
function press(key: string, extra: Partial<KeyboardEventInit> = {}): void {
  const target = document.activeElement instanceof HTMLElement ? document.activeElement : document.body;
  fireEvent.keyDown(target, { key, ...extra });
}
const cursorCalls = (calls: readonly Call[]): unknown[] => calls.filter((c) => c[0] === 'cursor').map((c) => c[1]);

beforeEach(() => {
  window.localStorage.clear();
  resetCardPeek();
});
afterEach(() => { cleanup(); useSessionStore.getState().reset(); resetCardPeek(); });

describe('the Board keys (W8-BOARD §5.7, 1440x900)', () => {
  it('J/K/H/L, the arrows, Home and End move the cursor and focus its card', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} />);
    press('j');
    expect(document.activeElement).toBe(screen.getByTestId('card-b1'));
    press('ArrowDown');
    press('l');
    press('ArrowRight');
    press('h');
    press('ArrowLeft');
    press('k');
    press('End');
    press('Home');
    press('ArrowUp');
    expect(cursorCalls(calls)).toEqual(['b1', 'b2', 'p1', 'r1', 'p1', 'b1', 'b2', 'b1']);
    expect(document.activeElement).toBe(screen.getByTestId('card-b1'));
  });

  it('two keys before the Board draws again each count from where the first left the cursor', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="r1" />);
    act(() => {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'h', bubbles: true, cancelable: true }));
      window.dispatchEvent(new KeyboardEvent('keydown', { key: 'h', bubbles: true, cancelable: true }));
    });
    expect(cursorCalls(calls)).toEqual(['p1', 'b1']);
    expect(document.activeElement).toBe(screen.getByTestId('card-b1'));
  });

  it('with no cursor the keys act on the card under the pointer', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} hovered="p1" />);
    press('b');
    press('j');
    expect(calls).toEqual([['action', 'return_to_backlog', 'p1'], ['cursor', 'p1']]);
  });

  it('Enter opens the card and moves the focus into the panel; Esc there is the panel’s own', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="p1" />);
    screen.getByTestId('card-p1').focus();
    press('Enter');
    expect(calls).toEqual([['open', 'p1', true]]);
    expect(document.activeElement).toBe(screen.getByTestId('panel-tab'));
    // Keys inside the panel never reach the Board.
    press('j');
    press('Escape');
    expect(calls).toEqual([['open', 'p1', true]]);
  });

  it('Space peeks with the focus left on the Board, the peek follows J/K, and Space again closes it', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="b1" />);
    screen.getByTestId('card-b1').focus();
    press(' ');
    expect(screen.getByTestId('panel').getAttribute('data-card')).toBe('b1');
    expect(document.activeElement).toBe(screen.getByTestId('card-b1'));
    press('j');
    expect(screen.getByTestId('panel').getAttribute('data-card')).toBe('b2');
    expect(getCardPeek().openCardId).toBe('b2');
    expect(document.activeElement).toBe(screen.getByTestId('card-b2'));
    press(' ');
    expect(screen.queryByTestId('panel')).toBeNull();
    expect(calls).toEqual([['open', 'b1', false], ['cursor', 'b2'], ['open', 'b2', false], ['close']]);
  });

  it('Esc drops the cursor when no panel is open, and leaves it while one is', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="b2" />);
    press(' ');
    press('Escape');
    expect(cursorCalls(calls)).toEqual([]);
    act(() => { getCardPeek().close?.(); });
    press('Escape');
    expect(cursorCalls(calls)).toEqual([null]);
  });

  it('X, E, D and B run the card’s keyed item, and do nothing on a card that offers none', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="b1" />);
    for (const key of ['x', 'e', 'd', 'b']) press(key);
    press('j'); // b2: its tick is disabled
    press('x');
    press('l'); // p1
    for (const key of ['x', 'e', 'd', 'b']) press(key);
    press('l'); // r1: nothing keyed
    for (const key of ['x', 'e', 'd', 'b']) press(key);
    expect(calls.filter((c) => c[0] === 'action')).toEqual([
      ['action', 'choose', 'b1'], ['action', 'edit', 'b1'],
      ['action', 'view_changes', 'p1'], ['action', 'return_to_backlog', 'p1'],
    ]);
  });

  it('without the card’s items a key names its usual action and the Board decides', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="r1" withActions={false} />);
    press('b');
    expect(calls).toEqual([['action', 'return_to_backlog', 'r1']]);
  });

  it('M, Shift F10 and the menu key open the card’s menu; N, F, Shift F and Shift V reach the Board', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="p1" />);
    press('m');
    press('F10', { shiftKey: true });
    press('ContextMenu');
    press('n');
    press('f');
    press('F', { shiftKey: true });
    press('V', { shiftKey: true });
    expect(calls).toEqual([['menu', 'p1'], ['menu', 'p1'], ['menu', 'p1'], ['new'], ['filter'], ['clear-filters'], ['display']]);
  });

  it('never fires while typing, over a dialog, inside a drawer or a menu, with a modifier, while off or while the card’s changes are open', () => {
    const calls: Call[] = [];
    const { rerender } = render(<Board calls={calls} start="b1" />);
    const search = screen.getByRole('textbox', { name: 'Search the cards' });
    search.focus();
    press('j');
    press('n');
    press('ArrowDown');
    expect(calls).toEqual([]);
    search.blur();
    for (const mod of [{ metaKey: true }, { ctrlKey: true }, { altKey: true }]) press('j', mod);
    // A dialog, a menu and a drawer own their keys.
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.append(dialog);
    press('j');
    dialog.remove();
    for (const owner of ['menu', 'drawer', 'popover']) {
      const host = document.createElement('div');
      host.setAttribute('data-part', owner);
      const inside = document.createElement('button');
      host.append(inside);
      document.body.append(host);
      fireEvent.keyDown(inside, { key: 'j' });
      host.remove();
    }
    act(() => { useSessionStore.setState({ cardDiff: { sessionId: 'ses_x', cardId: 'b1', expanded: false } }); });
    press('j');
    act(() => { useSessionStore.setState({ cardDiff: null }); });
    rerender(<Board calls={calls} start="b1" enabled={false} />);
    press('j');
    expect(calls).toEqual([]);
  });

  it('with single keys off the letters stop, while the arrows and Enter still work', () => {
    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    const calls: Call[] = [];
    render(<Board calls={calls} />);
    press('j');
    press('n');
    press('ArrowDown');
    press('Enter');
    expect(calls).toEqual([['cursor', 'b1'], ['open', 'b1', true]]);
  });

  it('Enter, Space and the arrows on a focused control stay that control’s own keys', () => {
    const calls: Call[] = [];
    render(<Board calls={calls} start="b1" />);
    const button = screen.getByTestId('toolbar-button');
    button.focus();
    press('Enter');
    press(' ');
    press('ArrowDown');
    expect(calls).toEqual([]);
    // A letter is still the Board's.
    press('j');
    expect(cursorCalls(calls)).toEqual(['b2']);
  });

  it('a g sequence’s second key never reaches the Board', () => {
    const calls: Call[] = [];
    const went: string[] = [];
    function Shell(): ReactElement {
      useAppShortcuts({ onPalette: vi.fn(), onShortcuts: vi.fn(), onSidebar: vi.fn(), onGo: (page) => { went.push(page); } });
      return <Board calls={calls} start="b1" />;
    }
    render(<Shell />);
    press('g');
    press('e');
    press('g');
    press('b');
    expect(went).toEqual(['sessions', 'builder']);
    expect(calls).toEqual([]);
    // Alone, the same key is the Board's.
    press('e');
    expect(calls).toEqual([['action', 'edit', 'b1']]);
  });
});

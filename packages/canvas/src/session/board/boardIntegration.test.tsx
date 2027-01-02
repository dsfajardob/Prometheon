import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { StrictMode } from 'react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createPluginRegistry } from '@prometheon/contracts';
import type { Session } from '@prometheon/contracts';
import { useAttentionStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { STARTER_INSPECTOR_PLUGINS } from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { forgetCardDetailTab } from '../CardDetailDrawer';
import { forgetCardDrafts } from '../CardPanelAbout';
import { resetCardPeek } from '../cardPeek';
import { SessionWorkspace } from '../SessionWorkspace';
import { boardSessionViewPlugin } from '../sessionViews';
import { writeBoardFilters } from './boardView';
import { BOARD_DISPLAY_KEY, NO_BOARD_FILTERS } from './types';

/** The Board on the session page, with its side panel, its keys and its menus wired together (W8-BOARD §9). */
const S = 'ses_board_together';
const SESSION: Session = makeSession({
  id: S,
  status: 'Running',
  cards: [
    makeCard({ id: 'crd_1', session_id: S, code: 'K-1', title: 'Join form', column: 'Backlog', tags: ['web'] }),
    makeCard({ id: 'crd_2', session_id: S, code: 'K-2', title: 'Price table', column: 'Backlog', tags: ['api'] }),
    makeCard({ id: 'crd_3', session_id: S, code: 'K-3', title: 'Search box', column: 'InProgress', acceptance_criteria: 'Works offline' }),
    makeCard({ id: 'crd_4', session_id: S, code: 'K-4', title: 'Footer links', column: 'InProgress' }),
    makeCard({ id: 'crd_5', session_id: S, code: 'K-5', title: 'Logo', column: 'Done' }),
  ],
});
const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, { sessionViews: [boardSessionViewPlugin] });

function Page(): ReactElement | null {
  const live = useSessionStore((state) => state.sessions.find((s) => s.id === S));
  if (live === undefined) return null;
  return (
    <SessionWorkspace
      session={live}
      activeTab="board"
      agents={[]}
      flows={[]}
      invocations={[]}
      registry={registry}
      onChangeTab={vi.fn()}
      onBackToHome={vi.fn()}
    />
  );
}

const card = (code: string): HTMLElement => screen.getByTestId(`board-card-${code}`);
const cursor = (): string | null => useSessionStore.getState().boardCardFocus[S] ?? null;
const panel = (): HTMLElement | null => screen.queryByTestId('card-detail-drawer');
const press = (key: string, on?: Element | null): void => { fireEvent.keyDown(on ?? document.activeElement ?? document.body, { key }); };
const itemTexts = (root: HTMLElement): string[] => Array.from(root.querySelectorAll('[role="menuitem"]'), (item) => item.textContent ?? '');

async function mountBoard(strict = false): Promise<void> {
  render(strict ? <StrictMode><Page /></StrictMode> : <Page />);
  await screen.findByTestId('session-view-board');
}

/** Puts the Board's cursor on a card, as a click on it would without opening it. */
function cursorOn(code: string): void {
  act(() => { card(code).focus(); });
  expect(cursor()).toBe(code);
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
  useSessionStore.setState({ sessions: [SESSION], gates: [] });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  useSessionStore.getState().reset();
  resetCardPeek();
  forgetCardDetailTab();
  forgetCardDrafts();
  writeBoardFilters(S, NO_BOARD_FILTERS);
  window.localStorage.removeItem(BOARD_DISPLAY_KEY);
});

describe('the Board with its panel and its keys', () => {
  it('J then Space peeks at the next card, Space again closes the peek; the panel lies over the lanes', async () => {
    await mountBoard();
    cursorOn('K-1');
    press('j');
    expect(cursor()).toBe('K-2');
    expect(document.activeElement).toBe(card('K-2'));
    press(' ');
    const open = panel();
    expect(open).not.toBeNull();
    expect(within(open ?? document.body).getByTestId('card-panel-column').textContent).toBe('Backlog');
    expect(screen.getByTestId('card-detail-drawer').textContent).toContain('Price table');
    // The open card is the selected one on the Board, and the focus stayed there.
    expect(card('K-2').getAttribute('aria-current')).toBe('true');
    expect(document.activeElement).toBe(card('K-2'));
    // On the Board the panel overlays the lanes at every width (§12.1).
    expect(screen.getByTestId('session-drawer-host').className.split(/\s+/)).toContain('absolute');
    press(' ');
    expect(panel()).toBeNull();
    expect(card('K-2').hasAttribute('aria-current')).toBe(false);
  });

  it('the lanes gain the panel’s width to scroll into and the toolbar leaves it free; the columns keep their width', async () => {
    // Layout, measured: the panel's host is 540 px wide at the right while it holds a drawer.
    const observers: (() => void)[] = [];
    vi.stubGlobal('ResizeObserver', class {
      private readonly run: () => void;
      constructor(run: () => void) { this.run = run; }
      observe(): void { observers.push(this.run); this.run(); }
      disconnect(): void { /* the test ends with the page */ }
    });
    const box = (left: number, right: number): DOMRect => DOMRect.fromRect({ x: left, y: 0, width: right - left, height: 800 });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function measured(this: HTMLElement): DOMRect {
      if (this.dataset['testid'] === 'session-drawer-host') return this.childElementCount === 0 ? box(1440, 1440) : box(900, 1440);
      return box(0, 1440);
    });
    await mountBoard();
    const lanes = screen.getByTestId('board-lanes');
    const toolbar = screen.getByTestId('board-toolbar');
    const room = lanes.querySelector<HTMLElement>('[data-board-panel-room]');
    expect([room?.style.width, toolbar.style.paddingRight]).toEqual(['', '']);
    cursorOn('K-3');
    press(' ');
    expect(panel()).not.toBeNull();
    act(() => { for (const run of observers) run(); });
    expect([room?.style.width, lanes.style.scrollPaddingRight, toolbar.style.paddingRight]).toEqual(['540px', '540px', '540px']);
    // A spacer after the row, not padding: the row keeps the lanes' whole width.
    expect(lanes.style.paddingRight).toBe('');
    press(' ', card('K-3'));
    expect(panel()).toBeNull();
    act(() => { for (const run of observers) run(); });
    expect([room?.style.width, toolbar.style.paddingRight]).toEqual(['', '']);
  });

  it('Enter moves the focus into the panel (also in a Strict Mode build); J/K there step through the cards; Esc gives it back', async () => {
    await mountBoard(true);
    cursorOn('K-3');
    press('Enter');
    const open = panel();
    expect(open).not.toBeNull();
    expect(open?.contains(document.activeElement)).toBe(true);
    // J and K from inside the panel show the next and previous card, as its buttons do; the focus stays in it.
    press('j');
    await waitFor(() => { expect(panel()?.textContent).toContain('Footer links'); });
    expect(document.activeElement).toBe(within(panel() ?? document.body).getByTestId('card-detail-next'));
    expect(cursor()).toBe('K-4');
    press('k');
    await waitFor(() => { expect(panel()?.textContent).toContain('Search box'); });
    expect(panel()?.contains(document.activeElement)).toBe(true);
    expect(cursor()).toBe('K-3');
    press('Escape');
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(card('K-3'));
    expect(cursor()).toBe('K-3');
  });

  it('with the panel open, J shows the next card and keeps the tab that was chosen', async () => {
    await mountBoard();
    cursorOn('K-3');
    press(' ');
    fireEvent.click(within(panel() ?? document.body).getByTestId('card-detail-tab-review'));
    // The keys are the Board's again once the focus is back on a card.
    press('j', card('K-3'));
    expect(cursor()).toBe('K-4');
    await waitFor(() => {
      expect(panel()?.textContent).toContain('Footer links');
      expect(card('K-4').getAttribute('aria-current')).toBe('true');
    });
    expect(within(panel() ?? document.body).getByTestId('card-detail-tab-review').getAttribute('aria-selected')).toBe('true');
  });

  it('a held J moves the cursor at once and the open panel only once the key is let go', async () => {
    await mountBoard();
    cursorOn('K-1');
    press(' ');
    expect(panel()?.textContent).toContain('Join form');
    fireEvent.keyDown(card('K-1'), { key: 'j', repeat: true });
    expect(cursor()).toBe('K-2');
    // The panel still shows the card it had while the key repeats.
    expect(panel()?.textContent).toContain('Join form');
    // The panel shows the card, then tells the Board which card it shows (its selected look).
    await waitFor(() => {
      expect(panel()?.textContent).toContain('Price table');
      expect(card('K-2').getAttribute('aria-current')).toBe('true');
    });
  });

  it('a right-click lists the same items as the … button, each with its key', async () => {
    await mountBoard();
    fireEvent.contextMenu(card('K-3'), { clientX: 40, clientY: 60 });
    const atPoint = itemTexts(await screen.findByTestId('board-card-context-K-3'));
    expect(atPoint).toContain('Return to the Backlog…B');
    expect(panel()).toBeNull();
    press('Escape');
    await waitFor(() => { expect(screen.queryByTestId('board-card-context-K-3')).toBeNull(); });
    fireEvent.click(screen.getByTestId('board-card-menu-K-3'));
    expect(itemTexts(screen.getByTestId('board-card-menu-K-3-list'))).toEqual(atPoint);
    // Opening the menu neither opens the card nor leaves the menu behind other cards' menus.
    expect(panel()).toBeNull();
    expect(document.querySelectorAll('[role="menu"]')).toHaveLength(1);
  });

  it('M opens the card menu with the focus on its first item; the arrows then leave the cursor alone', async () => {
    await mountBoard();
    cursorOn('K-3');
    press('m');
    const menu = await screen.findByTestId('board-card-context-K-3');
    expect(menu.contains(document.activeElement)).toBe(true);
    expect(document.activeElement?.getAttribute('role')).toBe('menuitem');
    // Even a key that reaches the Board from the card does not move the cursor behind the open menu.
    press('ArrowDown', card('K-3'));
    press('j', card('K-3'));
    expect(cursor()).toBe('K-3');
    press('Escape');
    await waitFor(() => { expect(screen.queryByTestId('board-card-context-K-3')).toBeNull(); });
    expect(document.activeElement).toBe(card('K-3'));
    press('j');
    expect(cursor()).toBe('K-4');
  });

  it('B on an In progress card asks why it goes back; on a Backlog card it does nothing', async () => {
    await mountBoard();
    cursorOn('K-1');
    press('b');
    expect(screen.queryByTestId('board-return-dialog')).toBeNull();
    cursorOn('K-3');
    press('b');
    expect(await screen.findByTestId('board-return-dialog')).toBeTruthy();
  });

  it('a filter hides the cards that do not match and the column counts follow', async () => {
    await mountBoard();
    expect(screen.getByTestId('board-col-count-Backlog').textContent).toBe('2');
    fireEvent.click(screen.getByTestId('board-filter-button'));
    fireEvent.click(screen.getByTestId('board-filter-prop-tag'));
    fireEvent.click(screen.getByTestId('board-filter-option-tag-web'));
    expect(await screen.findByTestId('board-filter-chip-tag')).toBeTruthy();
    expect(screen.queryByTestId('board-card-K-2')).toBeNull();
    expect(screen.getByTestId('board-card-K-1')).toBeTruthy();
    expect(screen.getByTestId('board-col-count-Backlog').textContent).toBe('1');
    expect(screen.getByTestId('board-col-count-Backlog').title).toBe('1 of 2 cards');
    expect(screen.getByTestId('board-col-count-InProgress').textContent).toBe('0');
    fireEvent.click(screen.getByTestId('board-filter-chip-tag-remove'));
    expect(screen.getByTestId('board-card-K-2')).toBeTruthy();
  });

  it('F puts the focus in "Filter by…"; while the filter menu or Display is open the Board keys do nothing', async () => {
    await mountBoard();
    cursorOn('K-1');
    press('f');
    const query = await screen.findByTestId('board-filter-query');
    expect(document.activeElement).toBe(query);
    // A key that reaches the Board while the menu is open starts nothing behind it.
    press('n', document.body);
    press('j', document.body);
    expect(screen.queryByTestId('card-edit-dialog')).toBeNull();
    expect(cursor()).toBe('K-1');
    press('Escape');
    await waitFor(() => { expect(screen.queryByTestId('board-filter-menu')).toBeNull(); });
    fireEvent.keyDown(document.body, { key: 'V', shiftKey: true });
    expect(await screen.findByTestId('board-display-popover')).toBeTruthy();
    press('n', document.body);
    expect(screen.queryByTestId('card-edit-dialog')).toBeNull();
  });

  it('Display: the criteria off takes the chip away, and stays off after a remount', async () => {
    await mountBoard();
    expect(screen.getByTestId('board-card-criteria-K-3')).toBeTruthy();
    fireEvent.click(screen.getByTestId('board-display-button'));
    fireEvent.click(screen.getByTestId('board-display-prop-criteria'));
    expect(screen.queryByTestId('board-card-criteria-K-3')).toBeNull();
    cleanup();
    await mountBoard();
    expect(screen.getByTestId('board-card-K-3')).toBeTruthy();
    expect(screen.queryByTestId('board-card-criteria-K-3')).toBeNull();
  });

  it('hiding Done puts it in the tray at the end; a click on it brings it back', async () => {
    await mountBoard();
    fireEvent.click(screen.getByTestId('board-col-menu-Done'));
    fireEvent.click(screen.getByTestId('board-col-hide-Done'));
    expect(screen.queryByTestId('board-col-Done')).toBeNull();
    const tray = screen.getByTestId('board-hidden-stages');
    expect(screen.getByTestId('board-lanes').contains(tray)).toBe(true);
    fireEvent.click(within(tray).getByTestId('board-hidden-stage-Done'));
    expect(screen.getByTestId('board-col-Done')).toBeTruthy();
    expect(screen.queryByTestId('board-hidden-stages')).toBeNull();
  });

  it('the header and the filter count "Needs you" by one rule: a Blocked card needs the person', async () => {
    const blocked = makeCard({ id: 'crd_6', session_id: S, code: 'K-6', title: 'Broken build', column: 'Blocked' });
    // Blocked too, with no row of the daemon's yet: the card counts all the same.
    const later = makeCard({ id: 'crd_7', session_id: S, code: 'K-7', title: 'Flaky test', column: 'Blocked' });
    useSessionStore.setState({ sessions: [{ ...SESSION, cards: [...SESSION.cards, blocked, later] }] });
    const row = { session_id: S, session_title: 'Board', project_name: 'P', action_label: 'Look', waiting_since_utc_ms: 1 };
    useAttentionStore.setState({
      items: [
        // The daemon's row for the card is counted once, through the card.
        { ...row, id: 'att_card', kind: 'BlockedCard', card_code: 'K-6', sentence: 'K-6 is blocked' },
        { ...row, id: 'att_turn', kind: 'TurnWaitingForYou', sentence: 'The build step waits for you' },
      ],
      notices: [], activity: [], loaded: true,
    });
    await mountBoard();
    expect(screen.getByTestId('session-needs-you').textContent).toBe('Needs you: 3');
    fireEvent.click(screen.getByTestId('board-filter-button'));
    fireEvent.click(screen.getByTestId('board-filter-prop-state'));
    expect(screen.getByTestId('board-filter-option-state-needs_you').textContent).toBe('Needs you2');
    fireEvent.click(screen.getByTestId('board-filter-option-state-needs_you'));
    expect(screen.getByTestId('board-card-K-6')).toBeTruthy();
    expect(screen.queryByTestId('board-card-K-1')).toBeNull();
    useAttentionStore.setState({ items: [], notices: [], activity: [], loaded: false });
  });

  it('typing in the search never moves the cursor: J is a letter there', async () => {
    await mountBoard();
    cursorOn('K-1');
    const search = screen.getByTestId('board-search');
    act(() => { search.focus(); });
    press('j', search);
    fireEvent.change(search, { target: { value: 'j' } });
    expect(cursor()).toBe('K-1');
    expect(search).toHaveProperty('value', 'j');
    expect(document.activeElement).toBe(search);
    // The search is a filter like the others: "j" keeps the one card whose title has it.
    expect(screen.getByTestId('board-card-K-1')).toBeTruthy();
    expect(screen.queryByTestId('board-card-K-2')).toBeNull();
  });
});

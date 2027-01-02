import { useEffect, useRef } from 'react';
import type { CardId } from '@prometheon/contracts';
import { singleKeyShortcutsEnabled, useSessionStore } from '@prometheon/domain';
import { isDialogOpen, isEditableElementFocused } from '@prometheon/ui';
import { getCardPeek, requestPeekFocus, setPeekActions, setPeekOrder } from '../cardPeek';
import { locateCard, moveCursor, settleCursor } from './boardNav';
import type { BoardNavColumns, BoardNavMove } from './boardNav';
import type { CardActionId, CardActionItem } from './types';

/**
 * The attribute every Board card carries with its card id: the keys find the card to focus by it,
 * and the side panel gives the focus back to it when it closes.
 */
export const BOARD_CARD_ID_ATTR = 'data-board-card-id';

/** The key caps of the keyed card actions, as the menu and the `?` list write them. */
export const CARD_ACTION_KEYS: Readonly<Partial<Record<CardActionId, readonly string[]>>> = {
  open: ['Enter'],
  view_changes: ['D'],
  edit: ['E'],
  choose: ['X'],
  return_to_backlog: ['B'],
  take_out_of_round: ['B'],
};

export interface BoardKeysOptions {
  /** Visible card ids, one array per shown stage, in reading order. */
  readonly columns: BoardNavColumns;
  readonly cursorId: CardId | null;
  /** The card under the pointer (a ref's current value, never state). */
  readonly hoveredId: () => CardId | null;
  readonly onCursor: (id: CardId | null) => void;
  /** Opens the card in the side panel; `focusPanel` is true for `Enter` (the panel takes the focus itself). */
  readonly onOpen: (id: CardId, focusPanel: boolean) => void;
  readonly onAction: (id: CardActionId, cardId: CardId) => void;
  /** Opens the card's actions menu (`M`, `Shift F10`, the menu key). */
  readonly onMenu: (cardId: CardId) => void;
  readonly onNewCard: () => void;
  readonly onFilter: () => void;
  readonly onClearFilters: () => void;
  readonly onDisplay: () => void;
  /** Off while something else owns the keys (the card's changes are open). */
  readonly enabled: boolean;
  /**
   * The card's actions as its menu lists them. A key runs the enabled item whose `keys` hold it
   * (`B` returns a card or takes it out of the round), and does nothing on a card that offers no
   * such item; the side panel's `…` menu lists them too. Without it a key calls `onAction` with
   * its usual action and the Board decides.
   */
  readonly actionsOf?: ((cardId: CardId) => readonly CardActionItem[]) | undefined;
}

/** Where the Board's keys never reach: a side panel, a popover or a menu, a dialog. */
/** How long a held key's repeats must stop before the open panel shows the cursor's card. */
const PANEL_FOLLOW_MS = 120;

const OWN_KEYS_SELECTOR = '[data-part="drawer"], [data-part="popover"], [data-part="menu"], [role="menu"], [role="dialog"], [role="alertdialog"]';
/** Controls (and widgets) whose own keys `Enter`, `Space`, the arrows, `Home` and `End` stay. */
const CONTROL_SELECTOR = 'button, a[href], input, select, textarea, summary, [role="button"], [role="menuitem"], [role="tab"], [role="tablist"], [role="checkbox"], [role="switch"], [role="option"], [role="listbox"], [role="radiogroup"], [role="slider"], [role="separator"], [role="link"]';

const MOVES: Readonly<Partial<Record<string, BoardNavMove>>> = {
  j: 'down', ArrowDown: 'down',
  k: 'up', ArrowUp: 'up',
  l: 'right', ArrowRight: 'right',
  h: 'left', ArrowLeft: 'left',
  Home: 'first', End: 'last',
};
/** Letters that run a card's keyed action, and the action each runs when the Board lists none. */
const ACTION_LETTERS: Readonly<Partial<Record<string, CardActionId>>> = { x: 'choose', e: 'edit', d: 'view_changes', b: 'return_to_backlog' };

/** The Board card with `id`, if it is drawn. */
export function boardCardElement(id: CardId): HTMLElement | null {
  if (typeof document === 'undefined') return null;
  for (const el of document.querySelectorAll<HTMLElement>(`[${BOARD_CARD_ID_ATTR}]`)) {
    if (el.getAttribute(BOARD_CARD_ID_ATTR) === id) return el;
  }
  return null;
}

/** Gives the card the focus without a jump, then brings it into view (its column too). */
export function focusBoardCardElement(id: CardId): void {
  const el = boardCardElement(id);
  if (el === null) return;
  el.focus({ preventScroll: true });
  if (typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

/** Whether a key belongs to someone else than the Board. */
function keyIsNotOurs(event: KeyboardEvent): boolean {
  if (event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return true;
  if (isEditableElementFocused(event.target) || isDialogOpen()) return true;
  const target = event.target;
  return target instanceof Element && target.closest(OWN_KEYS_SELECTOR) !== null;
}

/** The item of the card's menu a key runs. */
function keyedItem(items: readonly CardActionItem[], cap: string): CardActionItem | null {
  return items.find((item) => item.disabled !== true && item.keys?.includes(cap) === true) ?? null;
}

/**
 * The Board's keys (W8-BOARD §5.7), answered on the card of the cursor, else the card under the
 * pointer: `J`/`K`/`H`/`L` and the arrows move the cursor (and the side panel follows it while
 * open), `Enter` opens the card and moves the focus into the panel, `Space` peeks and closes the
 * peek again, `Esc` drops the cursor when no panel is open, `X`/`E`/`D`/`B` run the card's keyed
 * actions, `M` opens its menu, `N` adds a card, `F` / `Shift F` filter and clear, `Shift V` shows
 * the Display options. One window listener in the bubble phase, after the shell's (whose `g`
 * sequences win); never while typing, over a dialog, inside a panel, popover or menu, with a
 * modifier held or while the card's changes are open; letters only while single keys are on.
 *
 * While mounted it also tells the side panel the Board's reading order (previous/next) and each
 * card's actions (the panel's `…` menu), and moves the cursor to a neighbour when its card stops
 * being shown.
 */
export function useBoardKeys(options: BoardKeysOptions): void {
  const current = useRef(options);
  // The cursor a key moved to before the Board re-rendered (two keys in one frame); each commit brings the truth.
  const movedTo = useRef<{ readonly id: CardId | null } | null>(null);
  // A held key moves the cursor on every repeat; the open panel follows once the repeats stop.
  const follow = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => (): void => { if (follow.current !== null) clearTimeout(follow.current); }, []);
  useEffect(() => {
    current.current = options;
    movedTo.current = null;
  });

  // The reading order for the panel's previous/next, while the Board is mounted.
  const { columns } = options;
  useEffect(() => { setPeekOrder(columns.flat()); }, [columns]);
  useEffect(() => (): void => { setPeekOrder([]); }, []);

  // A cursor whose card is no longer shown settles on a neighbour (the focus is left where it is).
  const shownBefore = useRef<BoardNavColumns>(columns);
  useEffect(() => {
    const before = shownBefore.current;
    shownBefore.current = columns;
    const { cursorId, onCursor } = current.current;
    const settled = settleCursor(columns, cursorId, before);
    if (settled !== cursorId) onCursor(settled);
  }, [columns]);

  // The panel's `…` menu lists the card's actions without the one that opens it.
  useEffect(() => setPeekActions((cardId) => {
    const { actionsOf } = current.current;
    if (actionsOf === undefined) return null;
    return { items: actionsOf(cardId).filter((item) => item.id !== 'open'), onAction: (id) => { current.current.onAction(id, cardId); } };
  }), []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      const o = current.current;
      if (!o.enabled || useSessionStore.getState().cardDiff !== null || keyIsNotOurs(event)) return;
      const key = event.key;
      const letter = /^[a-z]$/iu.test(key) ? key.toLowerCase() : null;
      if (letter !== null && !singleKeyShortcutsEnabled()) return;
      const shown = (id: CardId | null): CardId | null => (locateCard(o.columns, id) === null ? null : id);
      const cursorId = movedTo.current === null ? o.cursorId : movedTo.current.id;
      const subject = shown(cursorId) ?? shown(o.hoveredId());
      const claim = (): void => { event.preventDefault(); };
      const cursorTo = (id: CardId): void => {
        if (id !== cursorId) o.onCursor(id);
        movedTo.current = { id };
        focusBoardCardElement(id);
      };

      // A focused control keeps its own Enter, Space, arrows, Home and End; the letters stay the Board's.
      const onControl = letter === null && event.target instanceof Element && event.target.closest(CONTROL_SELECTOR) !== null;
      const move = event.shiftKey ? undefined : MOVES[key];
      if (move !== undefined) {
        if (onControl) return;
        const next = moveCursor(o.columns, subject, move);
        if (next === null) return;
        claim();
        cursorTo(next);
        // The open panel follows the cursor; the focus stays on the Board. A held key moves the
        // cursor at once and the panel after the last repeat, so it never opens every card passed.
        if (follow.current !== null) clearTimeout(follow.current);
        follow.current = null;
        const showNext = (): void => {
          const peek = getCardPeek();
          if (peek.openCardId !== null && peek.openCardId !== next) current.current.onOpen(next, false);
        };
        if (!event.repeat) showNext();
        else if (getCardPeek().openCardId !== null) {
          follow.current = setTimeout(() => {
            follow.current = null;
            showNext();
          }, PANEL_FOLLOW_MS);
        }
        return;
      }
      if ((key === 'Enter' || key === ' ') && onControl) return;
      if (key === 'Enter' && !event.shiftKey) {
        if (subject === null) return;
        claim();
        cursorTo(subject);
        requestPeekFocus(subject);
        o.onOpen(subject, true);
        return;
      }
      if (key === ' ' && !event.shiftKey) {
        if (subject === null) return;
        claim();
        const peek = getCardPeek();
        if (peek.openCardId === subject && peek.close !== null) {
          peek.close();
          return;
        }
        cursorTo(subject);
        o.onOpen(subject, false);
        return;
      }
      if (key === 'Escape') {
        // An open panel closes on its own Escape; without one the cursor goes.
        if (getCardPeek().openCardId !== null || cursorId === null) return;
        const focused = boardCardElement(cursorId);
        if (focused !== null && focused === document.activeElement) focused.blur();
        movedTo.current = { id: null };
        o.onCursor(null);
        return;
      }
      if (key === 'ContextMenu' || (key === 'F10' && event.shiftKey) || (letter === 'm' && !event.shiftKey)) {
        if (subject === null) return;
        claim();
        o.onMenu(subject);
        return;
      }
      if (letter === null) return;
      if (event.shiftKey) {
        if (letter === 'f') { claim(); o.onClearFilters(); }
        else if (letter === 'v') { claim(); o.onDisplay(); }
        return;
      }
      if (letter === 'n') { claim(); o.onNewCard(); return; }
      if (letter === 'f') { claim(); o.onFilter(); return; }
      const fallback = ACTION_LETTERS[letter];
      if (fallback === undefined || subject === null) return;
      if (o.actionsOf === undefined) {
        claim();
        o.onAction(fallback, subject);
        return;
      }
      const item = keyedItem(o.actionsOf(subject), letter.toUpperCase());
      if (item === null) return;
      claim();
      o.onAction(item.id, subject);
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, []);
}

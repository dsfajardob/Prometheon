import { useSyncExternalStore } from 'react';
import type { CardActionId, CardActionItem } from './board/types';

/** The actions of one card as its menu lists them, and how to run one. */
export interface PeekCardActions {
  readonly items: readonly CardActionItem[];
  readonly onAction: (id: CardActionId) => void;
}

/**
 * What the card side panel and the Board tell each other. The panel (`CardDetailDrawer`) says
 * which card it shows and how to close it while it is mounted; the Board says which cards it
 * shows, in reading order (column by column), and which actions each offers, while it is mounted.
 */
export interface CardPeekState {
  /** The card the side panel shows; null while no card panel is open. */
  readonly openCardId: string | null;
  /** Closes the side panel; null while none is open. */
  readonly close: (() => void) | null;
  /** The Board's visible cards, column by column; empty while no Board is mounted. */
  readonly order: readonly string[];
  /** The Board's actions for a card (the panel's `…` menu); null while no Board is mounted. */
  readonly actions: ((cardId: string) => PeekCardActions | null) | null;
}

const NONE: CardPeekState = { openCardId: null, close: null, order: [], actions: null };
let state: CardPeekState = NONE;
const listeners = new Set<() => void>();

function emit(next: CardPeekState): void {
  state = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return (): void => { listeners.delete(listener); };
}

/** The peek as it is now, for event handlers that must not re-render on it. */
export function getCardPeek(): CardPeekState {
  return state;
}

/** The peek, re-rendering when it changes. */
export function useCardPeek(): CardPeekState {
  return useSyncExternalStore(subscribe, getCardPeek, getCardPeek);
}

const sameOrder = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((id, i) => id === b[i]);

/** The Board's visible cards in reading order; `[]` when the Board goes away. */
export function setPeekOrder(order: readonly string[]): void {
  if (!sameOrder(state.order, order)) emit({ ...state, order });
}

/** The Board's actions per card, while it is mounted; the returned function takes them away again. */
export function setPeekActions(actions: (cardId: string) => PeekCardActions | null): () => void {
  emit({ ...state, actions });
  return (): void => {
    if (state.actions === actions) emit({ ...state, actions: null });
  };
}

/**
 * The side panel shows `cardId` and closes with `close`, until the returned function is called
 * (the panel unmounts). A panel that remounts for the next card releases before it takes over.
 */
export function showInPeek(cardId: string, close: () => void): () => void {
  emit({ ...state, openCardId: cardId, close });
  return (): void => {
    if (state.openCardId === cardId && state.close === close) emit({ ...state, openCardId: null, close: null });
  };
}

/** Where the panel puts the focus when it shows the card: its open tab, or one of its previous/next buttons. */
export type PeekFocusTarget = 'tab' | 'previous' | 'next';

let focusRequest: { readonly cardId: string; readonly target: PeekFocusTarget } | null = null;
const focusListeners = new Set<() => void>();

/**
 * Asks the panel that shows (or is about to show) `cardId` to take the focus: `Enter` on the
 * Board moves the focus into the panel, and previous/next keep it on their button.
 */
export function requestPeekFocus(cardId: string, target: PeekFocusTarget = 'tab'): void {
  focusRequest = { cardId, target };
  for (const listener of focusListeners) listener();
}

/** Whether a focus request waits for the panel of another card than `cardId` (the panel is moving on). */
export function peekFocusPendingElsewhere(cardId: string): boolean {
  return focusRequest !== null && focusRequest.cardId !== cardId;
}

/**
 * The panel of `cardId` answers a focus request for its card with `focus`, whether it was asked
 * before the panel mounted or while it is open. The returned function stops listening.
 */
export function watchPeekFocus(cardId: string, focus: (target: PeekFocusTarget) => void): () => void {
  const take = (): void => {
    const request = focusRequest;
    if (request === null || request.cardId !== cardId) return;
    focusRequest = null;
    focus(request.target);
  };
  take();
  focusListeners.add(take);
  return (): void => { focusListeners.delete(take); };
}

/** Back to nothing open, nothing listed (tests start from here). */
export function resetCardPeek(): void {
  focusRequest = null;
  emit(NONE);
}

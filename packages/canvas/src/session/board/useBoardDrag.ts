import { useCallback, useEffect, useRef, useState } from 'react';
import type { DragEvent, PointerEvent as ReactPointerEvent } from 'react';
import type { BoardColumn, SessionCard } from '@prometheon/contracts';
import { toast, useDragLook } from '@prometheon/ui';
import { cardTakenBack } from './cardFacts';

/** What dropping a card on a stage does. */
export type DropVerdict = 'return' | 'back_to_backlog' | 'cancel' | 'refuse';

/** Whether a card can be picked up: it drags, its drag is refused as it starts (with a word why), or it does not drag at all. */
export type DragStartRule = 'drag' | 'refuse' | 'none';

/**
 * The engine's rule, before any drop: a person moves a card only back to the Backlog; the run moves
 * it everywhere else. A card out of Backlog and Done (not an integration card) drags; a Done card
 * whose delivery was taken back drags while it can be redone; any other Done card refuses its drag
 * as it starts (it stays Done); Backlog and integration cards do not drag.
 */
export function dragStartRule(card: SessionCard, canRedo: boolean): DragStartRule {
  if (card.column === 'Backlog' || card.kind === 'integration') return 'none';
  if (card.column === 'Done') return cardTakenBack(card) && canRedo ? 'drag' : 'refuse';
  return 'drag';
}

/**
 * What a drop of `card` on `target` does: on its own stage it cancels; on the Backlog it asks to
 * return the card (with an optional comment) or, for a taken-back Done card, sends it back to the
 * Backlog; anywhere else, and for a card that does not drag, nothing.
 */
export function dropVerdict(card: SessionCard, target: BoardColumn, canRedo: boolean): DropVerdict {
  if (target === card.column) return 'cancel';
  if (target !== 'Backlog' || dragStartRule(card, canRedo) !== 'drag') return 'refuse';
  return card.column === 'Done' ? 'back_to_backlog' : 'return';
}

/** How a stage looks while a card is dragged: it takes the card, it is the card's own, or it does not take it. */
export type ColumnDragLook = 'target' | 'source' | 'refused';

export interface BoardDragOptions {
  readonly canRedo: boolean;
  /** A card dropped on the Backlog: the Board asks for the Return dialog. */
  readonly onReturn: (card: SessionCard) => void;
  /** A taken-back Done card dropped on the Backlog: the Board sends it back, as its button does. */
  readonly onBackToBacklog: (card: SessionCard) => void;
}

/** The handlers a card takes. */
export interface CardDragProps {
  readonly draggable: boolean;
  readonly onDragStart: (event: DragEvent<HTMLElement>) => void;
  readonly onDragEnd: () => void;
}

/** The handlers a stage takes. */
export interface ColumnDropProps {
  readonly onDragOver: (event: DragEvent<HTMLElement>) => void;
  readonly onDragLeave: (event: DragEvent<HTMLElement>) => void;
  readonly onDrop: (event: DragEvent<HTMLElement>) => void;
}

export interface BoardDrag {
  /** The card being dragged, if any. */
  readonly dragging: SessionCard | null;
  /** The stage under the pointer while a card is dragged. */
  readonly over: BoardColumn | null;
  readonly cardProps: (card: SessionCard) => CardDragProps;
  readonly columnProps: (column: BoardColumn) => ColumnDropProps;
  /** How a stage looks while a card is dragged; null while none is. */
  readonly columnLook: (column: BoardColumn) => ColumnDragLook | null;
  /** The stage is under the pointer and does not take the card: it says "The run moves cards here". */
  readonly refusedHere: (column: BoardColumn) => boolean;
  /** The card's theme-part state while it is the one dragged (`useDragLook`). */
  readonly cardPartState: (card: SessionCard) => 'dragging' | undefined;
}

/** Today's words for a Done card's refused drag. */
function sayDoneStaysDone(): void {
  toast.warning('A Done card stays Done', { description: 'Its work is finished; add a new card for anything more.' });
}

/**
 * Dragging on the Board (W8-BOARD §5.6). What a drop would do is shown before it: the Backlog is
 * the only target and the other stages refuse the card (a refused stage takes no drop, so letting
 * go there does nothing). `Esc` cancels the drag as the browser does.
 */
export function useBoardDrag(options: BoardDragOptions): BoardDrag {
  const { canRedo } = options;
  const [dragging, setDragging] = useState<SessionCard | null>(null);
  const [over, setOver] = useState<BoardColumn | null>(null);
  const { onDragStart: lookStart, onDragEnd: lookEnd, dragState } = useDragLook();
  // The latest callbacks, read when a drop lands.
  const current = useRef(options);
  useEffect(() => { current.current = options; });
  const draggingRef = useRef<SessionCard | null>(null);

  const end = useCallback((): void => {
    draggingRef.current = null;
    setDragging(null);
    setOver(null);
    lookEnd();
  }, [lookEnd]);

  const cardProps = useCallback((card: SessionCard): CardDragProps => ({
    draggable: dragStartRule(card, canRedo) !== 'none',
    onDragStart: (event: DragEvent<HTMLElement>): void => {
      const rule = dragStartRule(card, canRedo);
      if (rule !== 'drag') {
        event.preventDefault();
        if (rule === 'refuse') sayDoneStaysDone();
        return;
      }
      event.dataTransfer.setData('text/plain', card.code);
      event.dataTransfer.effectAllowed = 'move';
      draggingRef.current = card;
      setDragging(card);
      lookStart(event);
    },
    onDragEnd: end,
  }), [canRedo, lookStart, end]);

  const columnProps = useCallback((column: BoardColumn): ColumnDropProps => ({
    onDragOver: (event: DragEvent<HTMLElement>): void => {
      const card = draggingRef.current;
      if (card === null) return;
      setOver(column);
      const verdict = dropVerdict(card, column, canRedo);
      // Only a stage that takes the card (or its own, to cancel) accepts the drop.
      if (verdict === 'refuse') {
        event.dataTransfer.dropEffect = 'none';
        return;
      }
      event.preventDefault();
      event.dataTransfer.dropEffect = verdict === 'cancel' ? 'none' : 'move';
    },
    onDragLeave: (event: DragEvent<HTMLElement>): void => {
      const to = event.relatedTarget;
      if (to instanceof Node && event.currentTarget.contains(to)) return;
      setOver((was) => (was === column ? null : was));
    },
    onDrop: (event: DragEvent<HTMLElement>): void => {
      event.preventDefault();
      const card = draggingRef.current;
      end();
      if (card === null) return;
      const verdict = dropVerdict(card, column, canRedo);
      if (verdict === 'return') current.current.onReturn(card);
      else if (verdict === 'back_to_backlog') current.current.onBackToBacklog(card);
    },
  }), [canRedo, end]);

  const columnLook = (column: BoardColumn): ColumnDragLook | null => {
    if (dragging === null) return null;
    if (column === dragging.column) return 'source';
    return dropVerdict(dragging, column, canRedo) === 'refuse' ? 'refused' : 'target';
  };

  return {
    dragging,
    over,
    cardProps,
    columnProps,
    columnLook,
    refusedHere: (column) => over === column && columnLook(column) === 'refused',
    cardPartState: (card) => (dragging?.id === card.id ? dragState : undefined),
  };
}

/** Controls and cards: a press on one of them never pulls the lanes. */
const PULL_IGNORES = 'button, a, input, select, textarea, label, summary, [draggable="true"], [role="listitem"], [data-part="board-card"]';

/** The handlers the lanes container takes to be pulled sideways. */
export interface LanePullProps {
  readonly onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
}

/**
 * Pulling empty lane space sideways scrolls the lanes (as Linear's board does): a primary-button
 * press on the lanes themselves (not on a card or a control) drags the scroll with the pointer.
 */
export function useLanePull(): LanePullProps {
  const onPointerDown = useCallback((event: ReactPointerEvent<HTMLElement>): void => {
    if (event.button !== 0 || event.pointerType !== 'mouse') return;
    const lanes = event.currentTarget;
    const target = event.target;
    if (!(target instanceof Element) || target.closest(PULL_IGNORES) !== null) return;
    const startX = event.clientX;
    const startScroll = lanes.scrollLeft;
    const move = (e: PointerEvent): void => { lanes.scrollLeft = startScroll - (e.clientX - startX); };
    const up = (): void => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', up);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', up);
  }, []);
  return { onPointerDown };
}

import { useCallback, useLayoutEffect, useRef } from 'react';

// The nearest box that scrolls the list; the page itself when none does.
function scrollerOf(list: HTMLElement): HTMLElement | null {
  for (let node = list.parentElement; node !== null; node = node.parentElement) {
    const overflow = getComputedStyle(node).overflowY;
    if (overflow === 'auto' || overflow === 'scroll') return node;
  }
  const page = document.scrollingElement;
  return page instanceof HTMLElement ? page : null;
}

// Whether the browser keeps the place itself (CSS scroll anchoring) in this scroller.
function anchorsItself(scroller: HTMLElement): boolean {
  return typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('overflow-anchor', 'auto')
    && getComputedStyle(scroller).overflowAnchor !== 'none';
}

const topOfView = (scroller: HTMLElement): number => (scroller === document.scrollingElement ? 0 : scroller.getBoundingClientRect().top);

/** The row the reader is at: the first of the list still in sight at the scroller's top, and where it stands. */
interface ReadingPlace {
  readonly row: Element;
  readonly top: number;
  /** The reader is past the list's top; at its top, new rows show and nothing moves. */
  readonly pastTop: boolean;
}

/** The first row in sight at `viewTop`; a group that spans it (a round, a section) is looked into. */
function rowAt(parent: Element, viewTop: number, depth: number): Element | null {
  for (const row of Array.from(parent.children)) {
    const box = row.getBoundingClientRect();
    if (box.bottom <= viewTop) continue;
    if (box.top < viewTop && row.children.length > 0 && depth < 6) return rowAt(row, viewTop, depth + 1) ?? row;
    return row;
  }
  return null;
}

function placeIn(list: HTMLElement, scroller: HTMLElement): ReadingPlace | null {
  const viewTop = topOfView(scroller);
  const pastTop = list.getBoundingClientRect().top < viewTop - 1;
  const row = rowAt(list, viewTop, 0);
  return row === null ? null : { row, top: row.getBoundingClientRect().top, pastTop };
}

/**
 * Keeps the reader's place in a list that grows or shrinks at its top (newest first): the row
 * at the top of their view stays where it is when rows come or go above it, or a part above it
 * grows or shrinks; a reader at the list's top sees the new rows. After each change of `key`, and
 * whenever the list's size changes (a resize observer), the scroller moves by what the row under
 * the reader's eyes moved. A browser with scroll anchoring does this itself, unless the scroller
 * opts out with `overflow-anchor: none`, as a feed whose top should show new rows does.
 *
 * Returns the ref to put on the list, so a list that first renders later is watched from then.
 */
export function useKeepReadingPlace(key: string): (list: HTMLElement | null) => void {
  const listRef = useRef<HTMLElement | null>(null);
  const place = useRef<ReadingPlace | null>(null);
  const detach = useRef<(() => void) | null>(null);

  const keep = useCallback((): void => {
    const list = listRef.current;
    if (list === null) return;
    const scroller = scrollerOf(list);
    if (scroller === null) return;
    const held = place.current;
    if (held !== null && held.pastTop && held.row.isConnected && !anchorsItself(scroller)) {
      const moved = held.row.getBoundingClientRect().top - held.top;
      if (moved !== 0) scroller.scrollTop += moved;
    }
    place.current = placeIn(list, scroller);
  }, []);

  // After a commit that changed the rows.
  const keptFor = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (keptFor.current === key) return;
    keptFor.current = key;
    keep();
  }, [keep, key]);

  return useCallback((list: HTMLElement | null): void => {
    detach.current?.();
    detach.current = null;
    listRef.current = list;
    place.current = null;
    if (list === null) return;
    const scroller = scrollerOf(list);
    if (scroller === null) return;
    place.current = placeIn(list, scroller);
    // Reading moves the place; a size change of the list (a part that grows, a picture that loads) keeps it.
    const target: EventTarget = scroller === document.scrollingElement ? window : scroller;
    const read = (): void => { place.current = placeIn(list, scroller); };
    target.addEventListener('scroll', read, { passive: true });
    const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(keep);
    watch?.observe(list);
    detach.current = (): void => { target.removeEventListener('scroll', read); watch?.disconnect(); };
  }, [keep]);
}

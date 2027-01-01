import { useCallback, useLayoutEffect, useRef } from 'react';

const scrollsY = (style: CSSStyleDeclaration): boolean => style.overflowY === 'auto' || style.overflowY === 'scroll';

// The nearest box that scrolls the list up and down; the page itself when none does. A box that
// only scrolls sideways (a wide table's) has nothing below its fold and is passed over.
function scrollerOf(list: HTMLElement): HTMLElement | null {
  for (let node = list.parentElement; node !== null; node = node.parentElement) {
    if (scrollsY(getComputedStyle(node)) && node.scrollHeight > node.clientHeight) return node;
  }
  const page = document.scrollingElement;
  return page instanceof HTMLElement ? page : null;
}

const anchoringSupported = (): boolean => typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('overflow-anchor', 'auto');

// Whether the browser keeps the place itself (CSS scroll anchoring) in this scroller.
function anchorsItself(scroller: HTMLElement): boolean {
  return anchoringSupported() && getComputedStyle(scroller).overflowAnchor !== 'none';
}

// Whether the browser keeps the place in every box that could scroll the list: then nothing is watched.
function anchoredEverywhere(list: HTMLElement): boolean {
  if (!anchoringSupported()) return false;
  for (let node = list.parentElement; node !== null; node = node.parentElement) {
    const style = getComputedStyle(node);
    if (scrollsY(style) && style.overflowAnchor === 'none') return false;
  }
  return true;
}

const topOfView = (scroller: HTMLElement): number => (scroller === document.scrollingElement ? 0 : scroller.getBoundingClientRect().top);

/** Where the reader is: the first row of the list in sight at the scroller's top, read at one scroll position. */
interface ReadingPlace {
  readonly scroller: HTMLElement;
  readonly scrollTop: number;
  readonly row: Element;
  /** The row's top from the scroller's top. */
  readonly top: number;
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

// No place at the list's top (new rows show there) or once the list is scrolled past.
function placeIn(list: HTMLElement, scroller: HTMLElement): ReadingPlace | null {
  const viewTop = topOfView(scroller);
  const box = list.getBoundingClientRect();
  if (box.top >= viewTop - 1 || box.bottom <= viewTop) return null;
  const row = rowAt(list, viewTop, 0);
  return row === null ? null : { scroller, scrollTop: scroller.scrollTop, row, top: row.getBoundingClientRect().top - viewTop };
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
  // `false`: no list, or the browser keeps the place everywhere it could scroll.
  const watching = useRef(false);

  const keep = useCallback((): void => {
    const list = listRef.current;
    if (list === null || !watching.current) return;
    const scroller = scrollerOf(list);
    if (scroller === null) return;
    const held = place.current;
    // Only a place read at the scroll position there is now is kept: a scroll since, one that
    // shows the newest after a send, say, wins.
    if (held !== null && held.scroller === scroller && held.scrollTop === scroller.scrollTop && held.row.isConnected && !anchorsItself(scroller)) {
      const moved = held.row.getBoundingClientRect().top - topOfView(scroller) - held.top;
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
    watching.current = false;
    if (list === null || anchoredEverywhere(list)) return;
    watching.current = true;
    const read = (): void => {
      const scroller = scrollerOf(list);
      place.current = scroller === null ? null : placeIn(list, scroller);
    };
    read();
    // Reading moves the place (a scroll of the page or of a box that holds the list); a size
    // change of the list (a part that grows, a picture that loads) keeps it.
    const onScroll = (event: Event): void => {
      const target = event.target;
      if (target === document || (target instanceof Node && target.contains(list))) read();
    };
    document.addEventListener('scroll', onScroll, { capture: true, passive: true });
    const watch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(keep);
    watch?.observe(list);
    detach.current = (): void => { document.removeEventListener('scroll', onScroll, { capture: true }); watch?.disconnect(); };
  }, [keep]);
}

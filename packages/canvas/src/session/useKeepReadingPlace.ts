import { useEffect, useLayoutEffect, useRef } from 'react';
import type { RefObject } from 'react';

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

/**
 * Keeps the reader's place in a list that grows at its top (newest first). When `key` changes
 * (new rows) while the reader is past the list's top, the scroller moves down by what was added,
 * so the rows under their eyes stay put; while the list's top is in sight the new rows show. A
 * browser with scroll anchoring does this itself, unless the scroller opts out with
 * `overflow-anchor: none`, as a feed whose top should show new rows does.
 */
export function useKeepReadingPlace(listRef: RefObject<HTMLElement | null>, key: string): void {
  // The list's height when its rows were last `key`: only what new rows add moves the place.
  const seen = useRef<{ readonly key: string; height: number } | null>(null);
  // A change that is not new rows (a line that opens, a part inside that grows and keeps its own
  // place) moves nothing: the height is kept up to date so the next rows count only themselves.
  useEffect(() => {
    const list = listRef.current;
    if (list === null || typeof ResizeObserver === 'undefined') return undefined;
    const watch = new ResizeObserver(() => { if (seen.current !== null) seen.current.height = list.offsetHeight; });
    watch.observe(list);
    return (): void => { watch.disconnect(); };
  }, [listRef]);
  useLayoutEffect(() => {
    const list = listRef.current;
    if (list === null || seen.current?.key === key) return;
    const before = seen.current?.height ?? null;
    seen.current = { key, height: list.offsetHeight };
    const grown = before === null ? 0 : list.offsetHeight - before;
    if (grown <= 0) return;
    const scroller = scrollerOf(list);
    if (scroller === null || anchorsItself(scroller)) return;
    const visibleTop = scroller === document.scrollingElement ? 0 : scroller.getBoundingClientRect().top;
    if (list.getBoundingClientRect().top >= visibleTop - 1) return;
    scroller.scrollTop += grown;
  }, [listRef, key]);
}

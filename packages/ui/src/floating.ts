import { useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, RefObject } from 'react';

/** Where a hint or a tooltip prefers to go beside its anchor. */
export type FloatingSide = 'below' | 'above' | 'start';

interface Box {
  readonly top: number;
  readonly left: number;
  readonly width: number;
  readonly height: number;
}

const EDGE = 8;

/**
 * Pure. The window position of a floating box of `size` beside `anchor`: on `side` when it fits
 * there, else on the other side, and always kept inside the window's edges. `start` puts it left
 * of the anchor (below it when there is no room); `center` centers it on the anchor.
 */
export function placeFloating(
  anchor: Box,
  size: Pick<Box, 'width' | 'height'>,
  viewport: Pick<Box, 'width' | 'height'>,
  side: FloatingSide,
  gap: number,
  center: boolean,
): { readonly top: number; readonly left: number } {
  const clamp = (value: number, room: number): number => Math.max(EDGE, Math.min(value, room - EDGE));
  const [maxTop, maxLeft] = [viewport.height - size.height, viewport.width - size.width];
  const startLeft = anchor.left - gap - size.width;
  if (side === 'start' && startLeft >= EDGE) return { top: clamp(anchor.top, maxTop), left: startLeft };
  const below = anchor.top + anchor.height + gap;
  const above = anchor.top - gap - size.height;
  const fitsBelow = below + size.height <= viewport.height - EDGE;
  const fitsAbove = above >= EDGE;
  const top = side === 'above' ? (fitsAbove || !fitsBelow ? above : below) : (fitsBelow || !fitsAbove ? below : above);
  const left = center ? anchor.left + anchor.width / 2 - size.width / 2 : anchor.left;
  return { top: clamp(top, maxTop), left: clamp(left, maxLeft) };
}

/**
 * Keeps a floating element (`position: fixed`, so no scroll area cuts it off) beside
 * `anchorRef` and inside the window while `open`, following scrolls and resizes.
 */
export function useFloating<F extends HTMLElement>(
  anchorRef: RefObject<HTMLElement | null>,
  open: boolean,
  side: FloatingSide,
  options: { readonly gap?: number; readonly center?: boolean } = {},
): { readonly floatingRef: RefObject<F | null>; readonly style: CSSProperties } {
  const { gap = 6, center = false } = options;
  const floatingRef = useRef<F>(null);
  const applied = useRef({ top: 0, left: 0 });
  const [at, setAt] = useState<{ readonly top: number; readonly left: number } | null>(null);
  useLayoutEffect(() => {
    if (!open) {
      applied.current = { top: 0, left: 0 };
      setAt(null);
      return undefined;
    }
    const place = (): void => {
      const anchor = anchorRef.current?.getBoundingClientRect();
      const floating = floatingRef.current?.getBoundingClientRect();
      if (anchor === undefined || floating === undefined) return;
      // A transformed or filtered ancestor moves where `fixed` starts: measured, then taken off.
      const origin = { top: floating.top - applied.current.top, left: floating.left - applied.current.left };
      const want = placeFloating(anchor, floating, { width: window.innerWidth, height: window.innerHeight }, side, gap, center);
      applied.current = { top: want.top - origin.top, left: want.left - origin.left };
      setAt(applied.current);
    };
    place();
    window.addEventListener('resize', place);
    window.addEventListener('scroll', place, true);
    return (): void => {
      window.removeEventListener('resize', place);
      window.removeEventListener('scroll', place, true);
    };
  }, [anchorRef, open, side, gap, center]);
  const style: CSSProperties = at === null
    ? { position: 'fixed', top: 0, left: 0, visibility: 'hidden' }
    : { position: 'fixed', top: at.top, left: at.left };
  return { floatingRef, style };
}

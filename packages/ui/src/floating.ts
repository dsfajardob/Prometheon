import { useLayoutEffect, useRef, useState } from 'react';
import type { CSSProperties, RefObject } from 'react';

/** Where a hint, tooltip, or popover prefers to go beside its anchor. */
export type FloatingSide = 'below' | 'above' | 'start' | 'end';

export type FloatingAlign = 'start' | 'end' | 'center';

interface Box {
  readonly top: number;
  readonly left: number;
  readonly width: number;
  readonly height: number;
}

const EDGE = 8;

/**
 * Pure. The window position of a floating box of `size` beside `anchor`: on `side` when it fits
 * there, else on the other side, and always kept inside the window's edges. `start`/`end` put it
 * beside the anchor horizontally (falling back below/above when there is no room); `align` (or
 * `center`) aligns it along the cross-axis.
 */
export function placeFloating(
  anchor: Box,
  size: Pick<Box, 'width' | 'height'>,
  viewport: Pick<Box, 'width' | 'height'>,
  side: FloatingSide,
  gap: number,
  center: boolean,
  align?: FloatingAlign,
): { readonly top: number; readonly left: number } {
  const clamp = (value: number, room: number): number => Math.max(EDGE, Math.min(value, room - EDGE));
  const [maxTop, maxLeft] = [viewport.height - size.height, viewport.width - size.width];
  const startLeft = anchor.left - gap - size.width;
  const endLeft = anchor.left + anchor.width + gap;
  if (side === 'start' && startLeft >= EDGE) return { top: clamp(anchor.top, maxTop), left: startLeft };
  if (side === 'end' && endLeft + size.width <= viewport.width - EDGE) {
    return { top: clamp(anchor.top, maxTop), left: endLeft };
  }
  const below = anchor.top + anchor.height + gap;
  const above = anchor.top - gap - size.height;
  const fitsBelow = below + size.height <= viewport.height - EDGE;
  const fitsAbove = above >= EDGE;
  const top = side === 'above' ? (fitsAbove || !fitsBelow ? above : below) : (fitsBelow || !fitsAbove ? below : above);
  const resolvedAlign: FloatingAlign = align ?? (center ? 'center' : 'start');
  const left =
    resolvedAlign === 'center'
      ? anchor.left + anchor.width / 2 - size.width / 2
      : resolvedAlign === 'end'
        ? anchor.left + anchor.width - size.width
        : anchor.left;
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
  options: { readonly gap?: number; readonly center?: boolean; readonly align?: FloatingAlign } = {},
): { readonly floatingRef: RefObject<F | null>; readonly style: CSSProperties } {
  const { gap = 6, center = false, align } = options;
  const floatingRef = useRef<F>(null);
  const applied = useRef({ top: 0, left: 0 });
  const [at, setAt] = useState<{ readonly top: number; readonly left: number } | null>(null);
  useLayoutEffect(() => {
    // Closed, it keeps its last place: reopened, it is measured from there.
    if (!open) return undefined;
    const place = (): void => {
      const anchor = anchorRef.current?.getBoundingClientRect();
      const floating = floatingRef.current?.getBoundingClientRect();
      if (anchor === undefined || floating === undefined) return;
      // A transformed or filtered ancestor moves where `fixed` starts: measured, then taken off.
      const origin = { top: floating.top - applied.current.top, left: floating.left - applied.current.left };
      const want = placeFloating(
        anchor,
        floating,
        { width: window.innerWidth, height: window.innerHeight },
        side,
        gap,
        center,
        align,
      );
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
  }, [anchorRef, open, side, gap, center, align]);
  const style: CSSProperties = at === null
    ? { position: 'fixed', top: 0, left: 0, visibility: 'hidden' }
    : { position: 'fixed', top: at.top, left: at.left };
  return { floatingRef, style };
}

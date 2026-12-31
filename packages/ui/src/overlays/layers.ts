import { useEffect, useMemo, useRef } from 'react';

interface Layer {
  /** A hover hint takes Escape but no clicks: a click beside it still closes the menu under it. */
  readonly takesClicks: boolean;
}

/**
 * The overlays open now (popovers, menus, dialogs, hints), oldest first. Escape and a click
 * outside belong to the newest one only: Escape in a menu inside a dialog closes the menu, not
 * the dialog under it, and a click inside a dialog opened from a popover is not "outside" it.
 */
const openLayers: Layer[] = [];

export interface OverlayLayer {
  /** This overlay is the newest: Escape is its own. */
  readonly ownsKeys: () => boolean;
  /** No newer overlay that takes clicks is open: a click outside it is its own to close on. */
  readonly ownsClicks: () => boolean;
}

/** While `open`, this overlay is a layer of the stack. */
export function useOverlayLayer(open: boolean, takesClicks: boolean = true): OverlayLayer {
  const self = useRef<Layer>({ takesClicks });
  useEffect(() => {
    if (!open) return undefined;
    const layer = self.current;
    openLayers.push(layer);
    return (): void => {
      const at = openLayers.lastIndexOf(layer);
      if (at >= 0) openLayers.splice(at, 1);
    };
  }, [open]);
  return useMemo(
    (): OverlayLayer => ({
      ownsKeys: (): boolean => openLayers.at(-1) === self.current,
      ownsClicks: (): boolean => openLayers.findLast((layer) => layer.takesClicks) === self.current,
    }),
    [],
  );
}

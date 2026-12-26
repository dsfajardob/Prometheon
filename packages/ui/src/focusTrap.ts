import { useLayoutEffect, useState } from 'react';
import type { KeyboardEvent, RefObject } from 'react';

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function focusablesIn(panel: HTMLElement): readonly HTMLElement[] {
  return Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE));
}

/**
 * Tab and Shift+Tab go round inside `panel`: from its last control to its first and back. A trap
 * opened inside this one (a dialog over a drawer) keeps its own Tab.
 */
export function trapTab(event: KeyboardEvent, panel: HTMLElement | null): void {
  if (event.key !== 'Tab' || panel === null) return;
  event.stopPropagation();
  const controls = focusablesIn(panel);
  const first = controls[0];
  const last = controls[controls.length - 1];
  if (first === undefined || last === undefined) {
    event.preventDefault();
    return;
  }
  const active = document.activeElement;
  const inside = panel.contains(active);
  if (event.shiftKey ? active === first || active === panel || !inside : active === last || !inside) {
    event.preventDefault();
    (event.shiftKey ? last : first).focus();
  }
}

/**
 * While the surface is mounted the focus is inside it: it starts where the caller put it
 * (`autoFocus`) or on `initial(panel)`, and on close it goes back to the control that had it before
 * the surface opened, unless the user has already moved it elsewhere on purpose.
 */
export function useFocusReturn(
  panelRef: RefObject<HTMLElement | null>,
  initial: (panel: HTMLElement) => HTMLElement | null,
): void {
  // Read while the surface first renders, before any control of it takes the focus.
  const [opener] = useState<Element | null>(() => document.activeElement);
  const [pickInitial] = useState(() => initial);
  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (panel !== null && !panel.contains(document.activeElement)) pickInitial(panel)?.focus();
    return (): void => {
      const active = document.activeElement;
      const lost = active === null || active === document.body || (panel?.contains(active) ?? false);
      if (lost && opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, [opener, panelRef, pickInitial]);
}

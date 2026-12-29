import { useEffect, useRef } from 'react';
import type { AppPage } from '@prometheon/domain';
import { resolveShortcut, singleKeyShortcutsEnabled } from '@prometheon/domain';
import { isDialogOpen, isEditableElementFocused } from '@prometheon/ui';

/** The modifier key's name where the app runs: ⌘ on a Mac, Ctrl elsewhere. */
export function modifierKeyLabel(): string {
  const platform = typeof navigator === 'undefined' ? '' : navigator.userAgent;
  return /Mac|iPhone|iPad/.test(platform) ? '⌘' : 'Ctrl';
}

/** How long the second key of a `g` sequence is waited for. */
export const GO_SEQUENCE_TIMEOUT_MS: number = 1_000;

export interface AppShortcutHandlers {
  readonly onPalette: () => void;
  readonly onShortcuts: () => void;
  readonly onSidebar: () => void;
  readonly onGo: (page: AppPage) => void;
  readonly onSafeTheme?: (() => void) | undefined;
}

/**
 * The app's one listener for the shell's shortcuts (the registry in `@prometheon/domain`). It
 * listens first (capture), so a `g` sequence's second key never reaches a screen's own key.
 */
export function useAppShortcuts(handlers: AppShortcutHandlers): void {
  const current = useRef(handlers);
  useEffect(() => { current.current = handlers; });
  useEffect(() => {
    let pendingGo = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const clearTimer = (): void => {
      if (timer !== null) clearTimeout(timer);
      timer = null;
    };
    const onKey = (event: KeyboardEvent): void => {
      const result = resolveShortcut({
        key: event.key, code: event.code, metaKey: event.metaKey, ctrlKey: event.ctrlKey, altKey: event.altKey, shiftKey: event.shiftKey,
        editable: isEditableElementFocused(event.target),
        dialogOpen: isDialogOpen(),
      }, pendingGo, singleKeyShortcutsEnabled());
      clearTimer();
      pendingGo = result.pendingGo;
      if (pendingGo) timer = setTimeout(() => { pendingGo = false; timer = null; }, GO_SEQUENCE_TIMEOUT_MS);
      const action = result.action;
      if (action === null) return;
      event.preventDefault();
      const h = current.current;
      switch (action.kind) {
        case 'palette': h.onPalette(); return;
        case 'shortcuts': h.onShortcuts(); return;
        case 'sidebar': h.onSidebar(); return;
        case 'safe-theme':
          event.stopPropagation();
          h.onSafeTheme?.();
          return;
        case 'go':
          event.stopPropagation();
          h.onGo(action.page);
          return;
        default:
          action satisfies never;
      }
    };
    window.addEventListener('keydown', onKey, true);
    return (): void => {
      clearTimer();
      window.removeEventListener('keydown', onKey, true);
    };
  }, []);
}

const openRequests = new Set<() => void>();

/** Opens the shell's one shortcuts list (the sidebar's Help menu asks for it this way). */
export function openKeyboardShortcuts(): void {
  for (const listener of openRequests) listener();
}

/** The shell, which draws the one `KeyboardShortcutsModal`, answers `openKeyboardShortcuts` with `onOpen`. */
export function useOpenKeyboardShortcutsRequest(onOpen: () => void): void {
  useEffect(() => {
    openRequests.add(onOpen);
    return (): void => { openRequests.delete(onOpen); };
  }, [onOpen]);
}

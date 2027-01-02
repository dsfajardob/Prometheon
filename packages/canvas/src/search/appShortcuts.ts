import { useEffect, useRef } from 'react';
import type { SessionViewTab } from '@prometheon/contracts';
import type { AppPage, NeedsYouStop } from '@prometheon/domain';
import {
  nextNeedsYouItem, resolveShortcut, singleKeyShortcutsEnabled, useAttentionStore, useNavigationStore, useSessionStore,
} from '@prometheon/domain';
import { announce, getLocale, isDialogOpen, isEditableElementFocused, translate } from '@prometheon/ui';
import { rememberSession } from '../session/SessionTreeBreadcrumb';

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
  /** `g n`; the app passes `openNextNeedsYou`. */
  readonly onNextNeedsYou?: (() => void) | undefined;
}

/** The item `g n` opened last, so the next press goes on from it. */
let lastNeedsYou: NeedsYouStop | null = null;

/**
 * `g n`: opens the next item of "Needs you" that belongs to a session, oldest first and round
 * again: a blocked card at the Board (as its row's Look does), an item that names a turn at the
 * Turn view with that turn picked, any other at the Summary. A session inside another that the
 * list does not hold is read first. With nothing waiting it says so and stays.
 */
export function openNextNeedsYou(): void {
  const item = nextNeedsYouItem(useAttentionStore.getState().items, lastNeedsYou);
  if (item === null) {
    announce(translate(getLocale(), 'home.needsYou.empty'));
    return;
  }
  lastNeedsYou = { id: item.id, session_id: item.session_id, waiting_since_utc_ms: item.waiting_since_utc_ms };
  const turnId = item.turn_id ?? null;
  const tab: SessionViewTab | undefined = item.kind === 'BlockedCard' ? 'board' : turnId === null ? undefined : 'turn';
  const open = (): void => {
    const nav = useNavigationStore.getState();
    nav.openSession(item.session_id, tab);
    // A leave guard may have kept the page: the turn is picked only once the session is open.
    if (turnId !== null && useNavigationStore.getState().activeSessionId === item.session_id) nav.setActiveTurnId(turnId);
  };
  const { client, sessions } = useSessionStore.getState();
  if ((item.top_session_id ?? null) === null || client === null || sessions.some((s) => s.id === item.session_id)) {
    open();
    return;
  }
  client.getSession(item.session_id).then((session) => { rememberSession(session); open(); }, () => undefined);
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
        case 'next-needs-you':
          event.stopPropagation();
          h.onNextNeedsYou?.();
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

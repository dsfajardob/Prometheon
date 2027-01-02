import { useEffect, useRef, useSyncExternalStore } from 'react';
import type { ReactElement } from 'react';

/** The one message the app's polite live region reads out now. */
let current = '';
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}

/**
 * Says `message` once through the app's live region. Callers say a change, so the same words
 * as last time are said again (a trailing no-break space makes them new text to the region).
 */
export function announce(message: string): void {
  const text = message.trim();
  if (text.length === 0) return;
  current = current === text ? `${text}\u00a0` : text;
  for (const listener of listeners) listener();
}

/**
 * Announces `message` when `state` changes, never on the first render and never when only the
 * message changes: a timer that ticks inside the message ("Running · 0:12") stays quiet until the
 * state it belongs to moves on. When `scope` changes (another session was opened) the new state
 * is taken as it is, without a word: it did not change, only what is looked at did.
 */
export function useAnnounceTransition(state: string, message: string, scope = ''): void {
  const previous = useRef({ state, scope });
  useEffect(() => {
    const was = previous.current;
    if (was.state === state && was.scope === scope) return;
    previous.current = { state, scope };
    if (was.scope === scope) announce(message);
  }, [state, message, scope]);
}

/**
 * The app's single polite live region: mount it once, at the root of the app. Components never
 * render their own; they call `announce` or `useAnnounceTransition`.
 */
export function LiveAnnouncer(): ReactElement {
  const message = useSyncExternalStore(subscribe, () => current, () => '');
  return (
    <div role="status" aria-live="polite" aria-atomic="true" className="sr-only" data-testid="live-announcer">
      {message}
    </div>
  );
}

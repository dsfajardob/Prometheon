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
 * Says `message` once through the app's live region. The same message twice in a row is said
 * once: a screen reader hears a change, never a repeat.
 */
export function announce(message: string): void {
  const text = message.trim();
  if (text.length === 0 || text === current) return;
  current = text;
  for (const listener of listeners) listener();
}

/**
 * Announces `message` when `state` changes, never on the first render and never when only the
 * message changes: a timer that ticks inside the message ("Running · 0:12") stays quiet until the
 * state it belongs to moves on.
 */
export function useAnnounceTransition(state: string, message: string): void {
  const previous = useRef(state);
  useEffect(() => {
    if (previous.current === state) return;
    previous.current = state;
    announce(message);
  }, [state, message]);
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

import { useSyncExternalStore } from 'react';

/** How often a live elapsed time moves on. */
export const LIVE_CLOCK_TICK_MS: number = 1_000;

// One interval for every live time on screen; it runs only while someone reads a running time.
const listeners = new Set<() => void>();
let nowMs = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (timer === null) {
    nowMs = Date.now();
    timer = setInterval((): void => {
      nowMs = Date.now();
      for (const notify of [...listeners]) notify();
    }, LIVE_CLOCK_TICK_MS);
  }
  return (): void => {
    listeners.delete(listener);
    if (listeners.size === 0 && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  };
}

const stayStill = (): (() => void) => (): void => {};
const readNow = (): number => nowMs;

/**
 * The clock every live elapsed time reads (through `liveElapsedMs`): one shared one-second
 * interval, never a timer per row or card, and it stops when no caller passes `running`.
 */
export function useLiveClock(running: boolean): number {
  return useSyncExternalStore(running ? subscribe : stayStill, readNow);
}

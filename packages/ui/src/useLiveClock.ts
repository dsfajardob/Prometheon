import { useSyncExternalStore } from 'react';

/** How often a live elapsed time moves on. */
const LIVE_CLOCK_TICK_MS = 1_000;

// One interval for every live time on screen; it runs only while someone reads a running time
// and the page can be seen. A hidden tab stops it; showing the tab again moves every time at once.
const listeners = new Set<() => void>();
let nowMs = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;
let watchingVisibility = false;

function pageHidden(): boolean {
  return typeof document !== 'undefined' && document.visibilityState === 'hidden';
}

function tick(): void {
  nowMs = Date.now();
  for (const notify of [...listeners]) notify();
}

function startTimer(): void {
  if (timer !== null || listeners.size === 0 || pageHidden()) return;
  timer = setInterval(tick, LIVE_CLOCK_TICK_MS);
}

function stopTimer(): void {
  if (timer === null) return;
  clearInterval(timer);
  timer = null;
}

function onVisibilityChange(): void {
  if (pageHidden()) { stopTimer(); return; }
  tick();
  startTimer();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (!watchingVisibility && typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', onVisibilityChange);
    watchingVisibility = true;
  }
  if (timer === null) nowMs = Date.now();
  startTimer();
  return (): void => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    stopTimer();
    if (watchingVisibility) {
      document.removeEventListener('visibilitychange', onVisibilityChange);
      watchingVisibility = false;
    }
  };
}

const stayStill = (): (() => void) => (): void => {};
const readNow = (): number => nowMs;
/**
 * The first render of a running time after the clock rested reads the time now, not the last
 * tick's: with no timer running, a time a second or more old is renewed. Calls within the same
 * second give the same value, as `useSyncExternalStore` asks.
 */
const readLiveNow = (): number => {
  if (timer === null && !pageHidden()) {
    const now = Date.now();
    if (now - nowMs >= LIVE_CLOCK_TICK_MS) nowMs = now;
  }
  return nowMs;
};

/**
 * The clock every live elapsed time reads (through `liveElapsedMs` or `sessionDurationMs`): one
 * shared one-second interval, never a timer per row or card. It stops when no caller passes
 * `running`, and while the tab is hidden.
 */
export function useLiveClock(running: boolean): number {
  return useSyncExternalStore(running ? subscribe : stayStill, running ? readLiveNow : readNow);
}

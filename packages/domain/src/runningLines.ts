import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { SessionId, WatchActiveInvocation } from '@prometheon/contracts';
import type { EventStreamClient } from './eventStreamClient';
import type { Spec003ApiClient } from './spec003ApiClient';
import { orderWatch } from './watchWallStore';

/**
 * What Home's "Running now" needs to say, in one line per session, which agent does what. It
 * reads the list of agents at work (`GET /api/watch/active`) and opens no stream of its own: no
 * follow per agent, as the Watch wall opens for its tiles. The global stream says when to read
 * again (an agent started or ended, a turn moved). None of its frames says what an agent does
 * now, so while an agent works the list is also read every {@link RUNNING_LINES_REFRESH_MS}.
 */

/** The least time between two reads. */
export const RUNNING_LINES_GAP_MS = 1_000;
/** While an agent works, the list is read again this often (skipped while the page is hidden). */
export const RUNNING_LINES_REFRESH_MS = 3_000;

export type RunningLinesReader = Required<Pick<Spec003ApiClient, 'getWatchActive'>>;
export type RunningLinesStream = Pick<EventStreamClient, 'subscribeGlobal'>;

export interface RunningLinesState {
  /** The agents at work now, by session id, the longest running first. */
  readonly bySession: Readonly<Record<SessionId, readonly WatchActiveInvocation[]>>;
  /** Of each session seen at work since the start, its agents at the last read that had some. */
  readonly lastSeen: Readonly<Record<SessionId, readonly WatchActiveInvocation[]>>;
  /** A read has answered since the start. */
  readonly loaded: boolean;
  /** The last read failed or the global stream is down: what is held may be old. */
  readonly stale: boolean;
  /**
   * Reads the list and keeps it current; returns the release. Shared: a start while it runs
   * joins the running read (its reader and stream are not used), and the read stops when the
   * last one releases.
   */
  readonly start: (reader: RunningLinesReader, stream: RunningLinesStream) => () => void;
}

/** What one line says: the agents at work in a session (or in the sessions inside it). */
export interface SessionAtWork {
  readonly agents: readonly WatchActiveInvocation[];
  /** The agents are the last ones seen, not known to be at work now. */
  readonly kept: boolean;
}

/**
 * The agents at work in any of `sessionIds` (a session and the sessions inside it); else the
 * last ones seen in them, `kept`; `null` when none was ever seen.
 */
export function sessionAtWork(
  state: Pick<RunningLinesState, 'bySession' | 'lastSeen' | 'stale'>,
  sessionIds: readonly SessionId[],
): SessionAtWork | null {
  const now = sessionIds.flatMap((id) => state.bySession[id] ?? []);
  if (now.length > 0) return { agents: sessionIds.length === 1 ? now : orderWatch(now), kept: state.stale };
  let kept: readonly WatchActiveInvocation[] | null = null;
  let keptAt = Number.NEGATIVE_INFINITY;
  for (const id of sessionIds) {
    const seen = state.lastSeen[id] ?? [];
    const at = Math.max(...seen.map((a) => a.running.started_at_utc_ms));
    if (seen.length > 0 && at > keptAt) { kept = seen; keptAt = at; }
  }
  return kept === null ? null : { agents: kept, kept: true };
}

/** What a line reads of an agent; a read that changes nothing of it changes nothing on screen. */
function lineKey(a: WatchActiveInvocation): string {
  const state = a.state == null ? null : a.state.kind === 'tool_call' ? `tool_call:${a.state.tool_name}` : a.state.kind;
  return JSON.stringify([a.running.invocation_id, a.agent_name, state, a.last_action ?? null, a.active_card_code ?? null, a.active_card_title ?? null]);
}

function sameAgents(a: readonly WatchActiveInvocation[], b: readonly WatchActiveInvocation[]): boolean {
  return a.length === b.length && a.every((entry, i) => {
    const other = b[i];
    return other !== undefined && lineKey(entry) === lineKey(other);
  });
}

function pageHidden(): boolean {
  return typeof document !== 'undefined' && document.visibilityState === 'hidden';
}

const EMPTY = { bySession: {}, lastSeen: {}, loaded: false, stale: false } as const;

export function createRunningLinesStore(): UseBoundStore<StoreApi<RunningLinesState>> {
  return create<RunningLinesState>((set, get) => {
    let generation = 0;
    let stopRun: () => void = (): void => {};
    let holders = 0;

    const stopAll = (): void => {
      generation += 1;
      stopRun();
      stopRun = (): void => {};
      set({ ...EMPTY });
    };

    /** One answer taken in: each session's agents keep their array while its line would not change. */
    const take = (list: readonly WatchActiveInvocation[]): void => {
      const held = get();
      const grouped = new Map<SessionId, WatchActiveInvocation[]>();
      for (const entry of orderWatch(list)) {
        const group = grouped.get(entry.session_id);
        if (group === undefined) grouped.set(entry.session_id, [entry]);
        else group.push(entry);
      }
      let changed = !held.loaded || grouped.size !== Object.keys(held.bySession).length;
      const bySession: Record<SessionId, readonly WatchActiveInvocation[]> = {};
      for (const [id, agents] of grouped) {
        const before = held.bySession[id];
        if (before !== undefined && sameAgents(before, agents)) {
          bySession[id] = before;
        } else {
          bySession[id] = agents;
          changed = true;
        }
      }
      if (changed) set({ bySession, lastSeen: { ...held.lastSeen, ...bySession }, loaded: true });
    };

    return {
      ...EMPTY,
      start: (reader, stream) => {
        let released = false;
        const release = (): void => {
          if (released) return;
          released = true;
          holders -= 1;
          if (holders === 0) stopAll();
        };
        holders += 1;
        if (holders > 1) return release;
        stopAll();
        const mine = generation;
        const current = (): boolean => mine === generation;
        let inFlight = false, waiting = false, readFailed = false, streamDown = false;
        let lastAt = Number.NEGATIVE_INFINITY;
        let gapTimer: ReturnType<typeof setTimeout> | null = null;
        let refreshTimer: ReturnType<typeof setTimeout> | null = null;

        const showStale = (): void => {
          const stale = readFailed || streamDown;
          if (get().stale !== stale) set({ stale });
        };
        const clearRefresh = (): void => {
          if (refreshTimer !== null) { clearTimeout(refreshTimer); refreshTimer = null; }
        };
        const scheduleRefresh = (): void => {
          if (refreshTimer !== null || Object.keys(get().bySession).length === 0) return;
          refreshTimer = setTimeout(() => {
            refreshTimer = null;
            if (!current()) return;
            if (pageHidden()) scheduleRefresh();
            else ask();
          }, RUNNING_LINES_REFRESH_MS);
        };
        /** Reads coalesced: one at a time, at most one more waiting, at least {@link RUNNING_LINES_GAP_MS} apart. */
        const ask = (): void => {
          if (!current()) return;
          if (inFlight) { waiting = true; return; }
          if (gapTimer !== null) return;
          const wait = lastAt + RUNNING_LINES_GAP_MS - Date.now();
          if (wait > 0) { gapTimer = setTimeout(() => { gapTimer = null; ask(); }, wait); return; }
          clearRefresh();
          inFlight = true;
          lastAt = Date.now();
          reader.getWatchActive().then(
            (answer) => {
              if (!current()) return;
              readFailed = false;
              take(answer.invocations);
              showStale();
            },
            () => {
              if (!current()) return;
              readFailed = true;
              showStale();
            },
          ).finally(() => {
            inFlight = false;
            if (!current()) return;
            if (waiting) { waiting = false; ask(); } else scheduleRefresh();
          });
        };

        const stopGlobal = stream.subscribeGlobal({
          // Every frame of the global stream is a session-level change: an agent started or ended, a turn moved.
          onEvent: () => { ask(); },
          onStateChange: (state) => {
            if (state === 'connected') {
              const wasDown = streamDown;
              streamDown = false;
              showStale();
              if (wasDown) ask();
            } else if (state !== 'connecting') {
              streamDown = true;
              showStale();
            }
          },
        });
        stopRun = (): void => {
          stopGlobal();
          clearRefresh();
          if (gapTimer !== null) { clearTimeout(gapTimer); gapTimer = null; }
        };
        ask();
        return release;
      },
    };
  });
}

/** The app's one reader of the running lines: started app-wide, read by Home's lines and the Sessions live dot. */
export const useRunningLinesStore: UseBoundStore<StoreApi<RunningLinesState>> = createRunningLinesStore();

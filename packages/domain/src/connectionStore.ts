import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { DaemonHealth } from '@prometheon/contracts';
import type { EventStreamClient } from './eventStreamClient';

/** `connecting`: not reached yet; `offline`: the socket was lost and tries again. */
export type ConnectionReach = 'connecting' | 'online' | 'offline';

export interface ConnectionWatchOptions {
  /** The app's one global socket: its reconnects (with `since_seq` replay) are what is watched. */
  readonly stream: Pick<EventStreamClient, 'subscribeGlobal'> | null;
  /** `GET /api/health`, read once at start and once after each reconnect. */
  readonly readHealth: () => Promise<Pick<DaemonHealth, 'version'>>;
  /** The version this page was built as; `null`: not known (a dev build), never compared. */
  readonly clientVersion: string | null;
}

export interface ConnectionStoreState {
  readonly reach: ConnectionReach;
  /** When the daemon was last reached; `null`: not in this window yet. */
  readonly lastSeenUtcMs: number | null;
  /** When the socket tries again; `null` while connected. */
  readonly retryAtUtcMs: number | null;
  /** Moves once a second while offline only: the app's one countdown clock. */
  readonly nowUtcMs: number;
  /** Set each time the socket came back after the app had said "Offline". */
  readonly backOnlineAtUtcMs: number | null;
  /** Set (to `backOnlineAtUtcMs`) when that reconnect also asked for what it missed (`since_seq`). */
  readonly caughtUpAtUtcMs: number | null;
  readonly daemonVersion: string | null;
  readonly clientVersion: string | null;
  readonly watch: (options: ConnectionWatchOptions) => () => void;
}

/** Why a control that changes a live run is off while the daemon cannot be reached. */
export const OFFLINE_REASON = 'Prometheon is not connected to its daemon. This works again once it reconnects.';

export const selectOfflineReason = (state: ConnectionStoreState): string | null =>
  state.reach === 'offline' ? OFFLINE_REASON : null;

/** The daemon answers with another version than this page was built as: the page should reload. */
export const selectVersionMismatch = (state: ConnectionStoreState): boolean =>
  state.daemonVersion !== null && state.clientVersion !== null && state.daemonVersion !== state.clientVersion;

/** Whole seconds before the next try; `null`: no try is set. */
export const selectRetrySeconds = (state: ConnectionStoreState): number | null =>
  state.retryAtUtcMs === null ? null : Math.max(0, Math.ceil((state.retryAtUtcMs - state.nowUtcMs) / 1_000));

/** A loss shorter than this is a blip: the app says nothing about it. */
export const OFFLINE_GRACE_MS = 2_000;

const INITIAL = {
  reach: 'connecting', lastSeenUtcMs: null, retryAtUtcMs: null, backOnlineAtUtcMs: null, caughtUpAtUtcMs: null, daemonVersion: null,
} as const satisfies Partial<ConnectionStoreState>;

export const useConnectionStore: UseBoundStore<StoreApi<ConnectionStoreState>> = create<ConnectionStoreState>()((set, get) => ({
  ...INITIAL,
  nowUtcMs: Date.now(),
  clientVersion: null,
  watch({ stream, readHealth, clientVersion }: ConnectionWatchOptions): () => void {
    set({ clientVersion });
    let stopped = false, lost = false, replayed = false;
    let tick: ReturnType<typeof setInterval> | null = null;
    let grace: ReturnType<typeof setTimeout> | null = null;
    const stopTick = (): void => {
      if (tick !== null) { clearInterval(tick); tick = null; }
      if (grace !== null) { clearTimeout(grace); grace = null; }
    };
    const readVersion = (): void => {
      readHealth().then((health) => { if (!stopped) set({ daemonVersion: health.version ?? null }); }, () => undefined);
    };
    readVersion();
    // No second socket and no second retry loop: the global socket's own are followed.
    const unsubscribe = stream?.subscribeGlobal({
      onRetryScheduled: (delayMs, cause) => {
        const now = Date.now();
        set({ retryAtUtcMs: now + delayMs, nowUtcMs: now });
        // A lagged close reopens at the tail at once: the daemon is there, nothing is said.
        if (cause === 'lagged' || lost) return;
        lost = true;
        if (get().reach === 'online') set({ lastSeenUtcMs: now });
        grace = setTimeout((): void => {
          grace = null;
          set({ reach: 'offline', nowUtcMs: Date.now() });
          tick ??= setInterval((): void => { set({ nowUtcMs: Date.now() }); }, 1_000);
        }, OFFLINE_GRACE_MS);
      },
      onOpened: (didReplay) => { replayed = didReplay; },
      onStateChange: (state) => {
        if (state !== 'connected') return;
        stopTick();
        const now = Date.now(), wasOffline = get().reach === 'offline';
        set({
          reach: 'online', lastSeenUtcMs: now, retryAtUtcMs: null, nowUtcMs: now,
          ...(wasOffline ? { backOnlineAtUtcMs: now, caughtUpAtUtcMs: replayed ? now : get().caughtUpAtUtcMs } : {}),
        });
        if (lost) readVersion();
        lost = false;
        replayed = false;
      },
    });
    return (): void => {
      stopped = true;
      stopTick();
      unsubscribe?.();
      set({ ...INITIAL, clientVersion: null });
    };
  },
}));

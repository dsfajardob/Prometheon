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
  /** Set each time a reconnect has asked for what it missed. */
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

const INITIAL = {
  reach: 'connecting', lastSeenUtcMs: null, retryAtUtcMs: null, caughtUpAtUtcMs: null, daemonVersion: null,
} as const satisfies Partial<ConnectionStoreState>;

export const useConnectionStore: UseBoundStore<StoreApi<ConnectionStoreState>> = create<ConnectionStoreState>()((set, get) => ({
  ...INITIAL,
  nowUtcMs: Date.now(),
  clientVersion: null,
  watch({ stream, readHealth, clientVersion }: ConnectionWatchOptions): () => void {
    set({ clientVersion });
    let stopped = false, away = false;
    let tick: ReturnType<typeof setInterval> | null = null;
    const stopTick = (): void => { if (tick !== null) { clearInterval(tick); tick = null; } };
    const readVersion = (): void => {
      readHealth().then((health) => { if (!stopped) set({ daemonVersion: health.version ?? null }); }, () => undefined);
    };
    readVersion();
    // No second socket and no second retry loop: the global socket's own are followed.
    const unsubscribe = stream?.subscribeGlobal({
      onRetryScheduled: (delayMs) => {
        const now = Date.now(), { reach, lastSeenUtcMs } = get();
        away = true;
        set({ reach: 'offline', retryAtUtcMs: now + delayMs, nowUtcMs: now, lastSeenUtcMs: reach === 'online' ? now : lastSeenUtcMs });
        tick ??= setInterval((): void => { set({ nowUtcMs: Date.now() }); }, 1_000);
      },
      onStateChange: (state) => {
        if (state !== 'connected') return;
        stopTick();
        const now = Date.now();
        // The socket reopened with `since_seq`: what was missed replays on it.
        set({ reach: 'online', lastSeenUtcMs: now, retryAtUtcMs: null, nowUtcMs: now, ...(away ? { caughtUpAtUtcMs: now } : {}) });
        if (away) readVersion();
        away = false;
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

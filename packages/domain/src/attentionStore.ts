import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { SessionId } from '@prometheon/contracts';
import type { ActivityRow, AttentionLists, AttentionRow } from './attentionApiClient';
import type { EventStreamClient } from './eventStreamClient';
import type { Spec003ApiClient } from './spec003ApiClient';

export type AttentionReader = Pick<Spec003ApiClient, 'listAttention'>;
export type AttentionStream = Pick<EventStreamClient, 'subscribeGlobal'>;

/**
 * What waits for the person, as the daemon derived it. The store parses nothing, sorts nothing
 * and words nothing: it holds the last snapshot (each list replaced whole, never appended to),
 * from a read of `GET /api/attention` or an `attention.changed` frame of `/ws/global`.
 */
export interface AttentionStoreState extends AttentionLists {
  /** False until the first read or frame; false again once dropped. */
  readonly loaded: boolean;
  /**
   * Keeps the snapshot current while watched. The first watcher subscribes to the global
   * stream's frames (one shared socket) and reads the route each time the socket opens, so once
   * on start and once after every reconnect; with no stream it reads the route once. Each
   * watcher calls its release; the last one ends the subscription and drops the snapshot.
   */
  readonly watch: (client: AttentionReader, stream: AttentionStream | null) => () => void;
  /**
   * Reads the route once. Its answer is kept unless a frame arrived (or the snapshot was
   * dropped) after the read started: then the newer lists stay. False when the read failed.
   */
  readonly read: (client: AttentionReader) => Promise<boolean>;
  /** The items of one session, in the daemon's order (never the notices). Count them with `.length`. */
  readonly forSession: (sessionId: SessionId) => readonly AttentionRow[];
  /** Drops one answered or gone row from `items` and `notices` so a read already out cannot put it back. */
  readonly dropItem: (itemId: string) => void;
  /** Ends any subscription and drops the snapshot. */
  readonly reset: () => void;
}

/** The number beside Home and in the tab's title: the items, never the notices. */
export const selectAttentionCount = (state: AttentionStoreState): number => state.items.length;

const NO_ROWS: readonly AttentionRow[] = Object.freeze([]);
const NO_ACTIVITY: readonly ActivityRow[] = Object.freeze([]);
const EMPTY = { items: NO_ROWS, notices: NO_ROWS, activity: NO_ACTIVITY, loaded: false } as const;

export function createAttentionStore(): UseBoundStore<StoreApi<AttentionStoreState>> {
  return create<AttentionStoreState>((set, get) => {
    // Outside the state: one subscription for every watcher; a mark that each frame and each drop
    // moves, so a read that started before them never overwrites what they left; the number of
    // reads started, so only the latest one's answer is kept; and the number of drops, so a
    // release from before a reset releases nothing.
    let watchers = 0;
    let unsubscribe: (() => void) | null = null;
    let mark = 0;
    let reads = 0;
    let drops = 0;
    const take = (lists: AttentionLists): void => {
      set({ items: lists.items, notices: lists.notices, activity: lists.activity, loaded: true });
    };
    const drop = (): void => {
      mark += 1;
      drops += 1;
      watchers = 0;
      const stop = unsubscribe;
      unsubscribe = null;
      stop?.();
      set(EMPTY);
    };
    const read = async (client: AttentionReader): Promise<boolean> => {
      const started = mark;
      const readNo = ++reads;
      try {
        const lists = await client.listAttention();
        // A read that lost to a newer frame or a later read still answered: it did not fail.
        if (mark === started && readNo === reads) take(lists);
        return true;
      } catch {
        // The last snapshot stays; the next open of the socket reads again.
        return false;
      }
    };

    return {
      ...EMPTY,
      read,
      watch: (client, stream) => {
        watchers += 1;
        if (watchers === 1) {
          if (stream === null) void read(client);
          else {
            unsubscribe = stream.subscribeGlobal({
              onAttention: (frame) => { mark += 1; take(frame.attention); },
              onStateChange: (state) => { if (state === 'connected') void read(client); },
            });
          }
        }
        const held = drops;
        let released = false;
        return (): void => {
          if (released || held !== drops) return;
          released = true;
          watchers -= 1;
          if (watchers === 0) drop();
        };
      },
      forSession: (sessionId) => get().items.filter((item) => item.session_id === sessionId),
      dropItem: (itemId) => {
        mark += 1;
        const current = get();
        const items = current.items.filter((item) => item.id !== itemId);
        const notices = current.notices.filter((item) => item.id !== itemId);
        if (items.length !== current.items.length || notices.length !== current.notices.length) {
          set({
            ...(items.length !== current.items.length ? { items } : {}),
            ...(notices.length !== current.notices.length ? { notices } : {}),
          });
        }
      },
      reset: drop,
    };
  });
}

export const useAttentionStore: UseBoundStore<StoreApi<AttentionStoreState>> = createAttentionStore();

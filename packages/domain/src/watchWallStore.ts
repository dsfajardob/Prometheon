import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { EphemeralPayload, WatchActiveInvocation } from '@prometheon/contracts';
import type { EventStreamClient } from './eventStreamClient';
import type { Spec003ApiClient } from './spec003ApiClient';

/** The Watch wall shows this many live tiles; every other agent at work goes to the list below. */
export const WATCH_WALL_MAX_TILES = 12;
/** The last lines a tile keeps of its agent's output. */
export const WATCH_TAIL_LINES = 6;

export type WatchWallReader = Required<Pick<Spec003ApiClient, 'getWatchActive'>>;
export type WatchWallStream = Pick<EventStreamClient, 'subscribeGlobal' | 'subscribeInvocation'>;

export interface WatchWallState {
  /** Every agent at work now, the longest running first. */
  readonly agents: readonly WatchActiveInvocation[];
  /** The first {@link WATCH_WALL_MAX_TILES} of `agents`: only these are followed live. */
  readonly tiles: readonly WatchActiveInvocation[];
  /** The agents past the tiles, in the same order. */
  readonly overflow: readonly WatchActiveInvocation[];
  /** The last output lines of each tile, by invocation id; the last line may still be growing. */
  readonly tails: Readonly<Record<string, readonly string[]>>;
  /** The invocations with an open follow stream. */
  readonly followed: readonly string[];
  readonly loading: boolean;
  readonly error: string | null;
  /** Reads the wall, keeps it in step with `/ws/global` and follows the tiles; returns the stop. */
  readonly start: (reader: WatchWallReader, stream: WatchWallStream) => () => void;
}

/** The longest running first, then by invocation id. */
export function orderWatch(list: readonly WatchActiveInvocation[]): WatchActiveInvocation[] {
  return [...list].sort((a, b) =>
    a.running.started_at_utc_ms - b.running.started_at_utc_ms
    || a.running.invocation_id.localeCompare(b.running.invocation_id));
}

/** Splits the wall into its tiles and the list below them. */
export function splitWall(
  list: readonly WatchActiveInvocation[],
  max: number = WATCH_WALL_MAX_TILES,
): { readonly tiles: WatchActiveInvocation[]; readonly overflow: WatchActiveInvocation[] } {
  return { tiles: list.slice(0, max), overflow: list.slice(max) };
}

/** Adds streamed `text` to a tail: the last line grows until a newline, at most `max` lines kept. */
export function appendTail(tail: readonly string[], text: string, max: number = WATCH_TAIL_LINES): string[] {
  const lines = [...tail];
  const last = lines.pop() ?? '';
  lines.push(...(last + text).split('\n'));
  return lines.slice(-max);
}

/** The entry with a live frame of its invocation taken in. */
function withProgress(entry: WatchActiveInvocation, payload: EphemeralPayload): WatchActiveInvocation {
  if (payload.type !== 'progress') return entry;
  return {
    ...entry,
    state: payload.state ?? null,
    last_action: payload.last_action ?? null,
    elapsed_ms: payload.elapsed_ms,
    tightest_limit_ratio: payload.tightest_limit_ratio ?? null,
    tightest_limit: payload.tightest_limit ?? null,
    ...(payload.active_card_id != null && payload.active_card_id !== entry.active_card_id
      ? { active_card_id: payload.active_card_id, active_card_code: null, active_card_title: null }
      : {}),
  };
}

const EMPTY = { agents: [], tiles: [], overflow: [], tails: {}, followed: [], loading: false, error: null } as const;

export function createWatchWallStore(): UseBoundStore<StoreApi<WatchWallState>> {
  return create<WatchWallState>((set, get) => {
    const follows = new Map<string, () => void>();
    let stopGlobal: (() => void) | null = null;
    let generation = 0;
    let reads = 0;

    const place = (agents: readonly WatchActiveInvocation[], stream: WatchWallStream): void => {
      const ordered = orderWatch(agents);
      const { tiles, overflow } = splitWall(ordered);
      const wanted = new Set(tiles.map((t) => t.running.invocation_id));
      for (const [id, stop] of follows) {
        if (!wanted.has(id)) { stop(); follows.delete(id); }
      }
      for (const id of wanted) {
        if (follows.has(id)) continue;
        follows.set(id, stream.subscribeInvocation(id, {
          onEphemeral: (event) => {
            if (event.invocation_id !== id) return;
            const { payload } = event;
            if (payload.type === 'text_delta') {
              set((s) => ({ tails: { ...s.tails, [id]: appendTail(s.tails[id] ?? [], payload.text) } }));
            } else if (payload.type === 'progress') {
              set((s) => {
                const next = s.agents.map((a) => (a.running.invocation_id === id ? withProgress(a, payload) : a));
                return { agents: next, ...splitWall(next) };
              });
            }
          },
        }));
      }
      const tails = Object.fromEntries(Object.entries(get().tails).filter(([id]) => wanted.has(id)));
      set({ agents: ordered, tiles, overflow, tails, followed: [...follows.keys()] });
    };

    const read = async (reader: WatchWallReader, stream: WatchWallStream, mine: number): Promise<void> => {
      reads += 1;
      const n = reads;
      set({ loading: true });
      try {
        const answer = await reader.getWatchActive();
        // Only the newest read counts: an older answer may still name an agent that has ended.
        if (mine !== generation || n !== reads) return;
        place(answer.invocations, stream);
        set({ loading: false, error: null });
      } catch (err: unknown) {
        if (mine !== generation || n !== reads) return;
        set({ loading: false, error: err instanceof Error ? err.message : String(err) });
      }
    };

    const stopAll = (): void => {
      generation += 1;
      stopGlobal?.();
      stopGlobal = null;
      for (const stop of follows.values()) stop();
      follows.clear();
      set({ ...EMPTY });
    };

    return {
      ...EMPTY,
      start: (reader, stream) => {
        stopAll();
        const mine = generation;
        stopGlobal = stream.subscribeGlobal({
          onEvent: (frame) => {
            if (frame.eventType === 'invocation_finished' && frame.invocation_id !== null) {
              const gone = frame.invocation_id;
              place(get().agents.filter((a) => a.running.invocation_id !== gone), stream);
            } else if (frame.eventType === 'invocation_started') {
              void read(reader, stream, mine);
            }
          },
          onStateChange: (state) => { if (state === 'connected') void read(reader, stream, mine); },
        });
        void read(reader, stream, mine);
        return (): void => { if (mine === generation) stopAll(); };
      },
    };
  });
}

export const useWatchWallStore: UseBoundStore<StoreApi<WatchWallState>> = createWatchWallStore();

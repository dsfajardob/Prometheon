import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { EphemeralPayload, InsideChangedEvent, LiveToolCall, TokenUsage, WatchActiveInvocation } from '@prometheon/contracts';
import type { EventStreamClient } from './eventStreamClient';
import { appendLiveText, mergeLiveToolCalls } from './liveProgress';
import type { Spec003ApiClient } from './spec003ApiClient';

/** The Watch wall shows this many live tiles; every other agent at work goes to the list below. */
export const WATCH_WALL_MAX_TILES = 12;
/** The last lines a tile keeps of its agent's output. */
export const WATCH_TAIL_LINES = 6;
/** The longest line a tile shows; a longer one (no newline yet) is cut at its start. */
export const WATCH_TAIL_LINE_CHARS = 240;
/** The least time between two reads of the wall. */
export const WATCH_REREAD_GAP_MS = 1_000;

export type WatchWallReader = Required<Pick<Spec003ApiClient, 'getWatchActive'>>;
export type WatchWallStream = Pick<EventStreamClient, 'subscribeGlobal' | 'subscribeInvocation'>;

/** What a followed tile streamed: its text so far (bounded as the session views bound it), its tokens and tool calls. */
export interface WatchLive {
  readonly text: string;
  readonly tokens: TokenUsage | null;
  readonly toolCalls: readonly LiveToolCall[];
  readonly toolCallsTotal: number | null;
  readonly incomplete: boolean;
}

export interface WatchWallState {
  /** Every agent at work now, in {@link orderWall}'s order: the tiles first. */
  readonly agents: readonly WatchActiveInvocation[];
  /** The first {@link WATCH_WALL_MAX_TILES} of `agents`: only these are followed live. */
  readonly tiles: readonly WatchActiveInvocation[];
  /** The agents past the tiles, in the same order. */
  readonly overflow: readonly WatchActiveInvocation[];
  /** The last output lines of each tile, by invocation id; the last line may still be growing. */
  readonly tails: Readonly<Record<string, readonly string[]>>;
  /** What each followed tile streamed, by invocation id: what its inspector shows while it runs. */
  readonly live: Readonly<Record<string, WatchLive>>;
  /** The sub-agents at work in each followed tile, by invocation id, from its `inside_changed` frames; goes with the tile. */
  readonly inside: Readonly<Record<string, InsideChangedEvent>>;
  /** The invocations with an open follow stream. */
  readonly followed: readonly string[];
  readonly loading: boolean;
  readonly error: string | null;
  /** Reads the wall, keeps it in step with `/ws/global` and follows the tiles; returns the stop. */
  readonly start: (reader: WatchWallReader, stream: WatchWallStream) => () => void;
}

/** The last `max` lines of `text`, each at most {@link WATCH_TAIL_LINE_CHARS} long (cut at its start). */
export function tailOf(text: string, max: number = WATCH_TAIL_LINES): string[] {
  return text.split('\n').slice(-max).map((line) =>
    (line.length > WATCH_TAIL_LINE_CHARS ? `…${line.slice(line.length - WATCH_TAIL_LINE_CHARS + 1)}` : line));
}

/** The longest running first, then by invocation id. */
export function orderWatch(list: readonly WatchActiveInvocation[]): WatchActiveInvocation[] {
  return [...list].sort((a, b) =>
    a.running.started_at_utc_ms - b.running.started_at_utc_ms
    || a.running.invocation_id.localeCompare(b.running.invocation_id));
}

const waitsForAnswer = (agent: WatchActiveInvocation): boolean => agent.state?.kind === 'waiting_answer';

/**
 * The wall's order: its tiles, then the list below them. An agent waiting for an answer takes a
 * tile before any agent that works; the tiles, and the list, stay in {@link orderWatch}'s order,
 * so a tile keeps its place when its agent starts or stops waiting.
 */
export function orderWall(list: readonly WatchActiveInvocation[], max: number = WATCH_WALL_MAX_TILES): WatchActiveInvocation[] {
  const ordered = orderWatch(list);
  if (ordered.length <= max) return ordered;
  const waiting = ordered.filter(waitsForAnswer).slice(0, max);
  const tiles = new Set([...waiting, ...ordered.filter((a) => !waitsForAnswer(a)).slice(0, max - waiting.length)]);
  return [...ordered.filter((a) => tiles.has(a)), ...ordered.filter((a) => !tiles.has(a))];
}

/** Splits the wall into its tiles and the list below them. */
export function splitWall(
  list: readonly WatchActiveInvocation[],
  max: number = WATCH_WALL_MAX_TILES,
): { readonly tiles: WatchActiveInvocation[]; readonly overflow: WatchActiveInvocation[] } {
  return { tiles: list.slice(0, max), overflow: list.slice(max) };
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
  };
}

/** Whether a live frame names a card other than the one the wall holds, whose code and title it must read. */
function cardMoved(entry: WatchActiveInvocation, payload: EphemeralPayload): boolean {
  return payload.type === 'progress' && payload.active_card_id != null && payload.active_card_id !== entry.active_card_id;
}

const NO_LIVE: WatchLive = { text: '', tokens: null, toolCalls: [], toolCallsTotal: null, incomplete: false };

/** A followed tile's live picture with one streamed frame taken in. */
function withFrame(live: WatchLive, payload: EphemeralPayload): WatchLive {
  switch (payload.type) {
    case 'text_delta': return { ...live, text: appendLiveText(live.text, payload.text) };
    case 'text_so_far': return { ...live, text: appendLiveText('', payload.text) };
    case 'progress': return {
      ...live,
      tokens: payload.reported_tokens ?? null,
      toolCalls: payload.recent_tool_calls ?? [],
      toolCallsTotal: payload.tool_calls_total ?? null,
      incomplete: payload.telemetry === 'incomplete',
    };
    case 'reasoning_delta': case 'reasoning_so_far': case 'log': case 'inside_changed': case 'replay_done':
      return live;
    default: return payload satisfies never;
  }
}

const EMPTY = { agents: [], tiles: [], overflow: [], tails: {}, live: {}, inside: {}, followed: [], loading: false, error: null } as const;
/** How many ended invocations the wall remembers, so a read already on its way cannot bring one back. */
const ENDED_KEPT = 500;

type ProgressPayload = Extract<EphemeralPayload, { readonly type: 'progress' }>;
type FrameHandle =
  | { readonly kind: 'raf'; readonly id: number }
  | { readonly kind: 'timeout'; readonly id: ReturnType<typeof setTimeout> };

function scheduleFrame(cb: () => void): FrameHandle {
  if (typeof requestAnimationFrame === 'function') {
    return { kind: 'raf', id: requestAnimationFrame(cb) };
  }
  return { kind: 'timeout', id: setTimeout(cb, 16) };
}

function cancelFrame(handle: FrameHandle): void {
  if (handle.kind === 'raf' && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(handle.id);
    return;
  }
  if (handle.kind === 'timeout') {
    clearTimeout(handle.id);
  }
}

function mergeProgressPayloads(prev: ProgressPayload, next: ProgressPayload): ProgressPayload {
  if (next.elapsed_ms < prev.elapsed_ms) return prev;
  const mergedToolCalls = mergeLiveToolCalls(prev.recent_tool_calls ?? [], next.recent_tool_calls ?? []);
  return {
    ...next,
    recent_tool_calls: [...mergedToolCalls],
  };
}

export function createWatchWallStore(): UseBoundStore<StoreApi<WatchWallState>> {
  return create<WatchWallState>((set, get) => {
    const follows = new Map<string, () => void>();
    let stopGlobal: (() => void) | null = null;
    let generation = 0;
    // Invocations that ended since the wall started: an answer read before the end still names them.
    const ended = new Set<string>();
    let request: () => void = (): void => {};
    let cancelReads: () => void = (): void => {};

    // High-frequency `progress` and `text_delta` frames are coalesced to one Zustand `set()` per
    // animation frame, and flushed synchronously before non-delta state changes (`text_so_far`,
    // `inside_changed`, `invocation_finished`, wall re-placement) or canceled cleanly in `stopAll`.
    const pendingProgress = new Map<string, ProgressPayload>();
    const pendingText = new Map<string, string[]>();
    let flushHandle: FrameHandle | null = null;

    const cancelFlush = (): void => {
      if (flushHandle !== null) {
        cancelFrame(flushHandle);
        flushHandle = null;
      }
    };

    const clearPending = (): void => {
      cancelFlush();
      pendingProgress.clear();
      pendingText.clear();
    };

    const flushEphemerals = (): void => {
      cancelFlush();
      if (pendingProgress.size === 0 && pendingText.size === 0) return;
      const progressBatch = new Map(pendingProgress);
      const textBatch = new Map(pendingText);
      pendingProgress.clear();
      pendingText.clear();
      set((st) => {
        let nextAgents = st.agents;
        let agentsChanged = false;
        let nextLive: Record<string, WatchLive> | null = null;
        let nextTails: Record<string, readonly string[]> | null = null;

        if (progressBatch.size > 0) {
          const mapped = st.agents.map((entry) => {
            const payload = progressBatch.get(entry.running.invocation_id);
            if (payload === undefined) return entry;
            agentsChanged = true;
            return withProgress(entry, payload);
          });
          if (agentsChanged) nextAgents = mapped;
          for (const [id, payload] of progressBatch) {
            if (!follows.has(id)) continue;
            nextLive ??= { ...st.live };
            nextLive[id] = withFrame(nextLive[id] ?? NO_LIVE, payload);
          }
        }

        for (const [id, chunks] of textBatch) {
          if (!follows.has(id) || chunks.length === 0) continue;
          const combined = chunks.length === 1 ? (chunks[0] ?? '') : chunks.join('');
          nextLive ??= { ...st.live };
          nextTails ??= { ...st.tails };
          const updated = withFrame(nextLive[id] ?? NO_LIVE, { type: 'text_delta', text: combined });
          nextLive[id] = updated;
          nextTails[id] = tailOf(updated.text);
        }

        if (!agentsChanged && nextLive === null && nextTails === null) return st;
        return {
          ...(agentsChanged ? { agents: nextAgents, ...splitWall(nextAgents) } : {}),
          ...(nextLive !== null ? { live: nextLive } : {}),
          ...(nextTails !== null ? { tails: nextTails } : {}),
        };
      });
    };

    const scheduleFlush = (): void => {
      if (flushHandle !== null) return;
      const mine = generation;
      flushHandle = scheduleFrame((): void => {
        flushHandle = null;
        if (mine !== generation) return;
        flushEphemerals();
      });
    };

    const place = (agents: readonly WatchActiveInvocation[], stream: WatchWallStream): void => {
      for (const id of ended) {
        pendingProgress.delete(id);
        pendingText.delete(id);
      }
      flushEphemerals();
      const ordered = orderWall(agents.filter((a) => !ended.has(a.running.invocation_id)));
      const { tiles, overflow } = splitWall(ordered);
      const wanted = new Set(tiles.map((t) => t.running.invocation_id));
      for (const [id, stop] of follows) {
        if (!wanted.has(id)) {
          stop();
          follows.delete(id);
          pendingProgress.delete(id);
          pendingText.delete(id);
        }
      }
      for (const id of wanted) {
        if (follows.has(id)) continue;
        follows.set(id, stream.subscribeInvocation(id, {
          onEphemeral: (event) => {
            if (event.invocation_id !== id) return;
            const { payload } = event;
            if (payload.type === 'progress') {
              const held = get().agents.find((a) => a.running.invocation_id === id);
              if (held !== undefined && cardMoved(held, payload)) request();
              const prev = pendingProgress.get(id);
              pendingProgress.set(id, prev === undefined ? payload : mergeProgressPayloads(prev, payload));
              scheduleFlush();
            } else if (payload.type === 'text_delta') {
              const bucket = pendingText.get(id);
              if (bucket === undefined) pendingText.set(id, [payload.text]);
              else bucket.push(payload.text);
              scheduleFlush();
            } else if (payload.type === 'text_so_far') {
              pendingText.delete(id);
              flushEphemerals();
              set((st) => {
                const live = withFrame(st.live[id] ?? NO_LIVE, payload);
                return { live: { ...st.live, [id]: live }, tails: { ...st.tails, [id]: tailOf(live.text) } };
              });
            } else if (payload.type === 'inside_changed') {
              flushEphemerals();
              const seen: InsideChangedEvent = {
                active_subagents: payload.active_subagents, working: payload.working ?? [],
                ...(payload.total_subagents != null ? { total_subagents: payload.total_subagents } : {}),
                ...(payload.failed_subagents != null ? { failed_subagents: payload.failed_subagents } : {}),
              };
              set((st) => ({ inside: { ...st.inside, [id]: seen } }));
            }
          },
        }));
      }
      const keep = <T,>(rec: Readonly<Record<string, T>>): Record<string, T> =>
        Object.fromEntries(Object.entries(rec).filter(([id]) => wanted.has(id)));
      set({ agents: ordered, tiles, overflow, tails: keep(get().tails), live: keep(get().live), inside: keep(get().inside), followed: [...follows.keys()] });
    };

    const stopAll = (): void => {
      generation += 1;
      clearPending();
      cancelReads();
      cancelReads = (): void => {};
      stopGlobal?.();
      stopGlobal = null;
      for (const stop of follows.values()) stop();
      follows.clear();
      ended.clear();
      request = (): void => {};
      set({ ...EMPTY });
    };

    /** Reads coalesced: one at a time, at most one more waiting, at least {@link WATCH_REREAD_GAP_MS} apart. */
    const reads = (reader: WatchWallReader, stream: WatchWallStream, mine: number): { readonly ask: () => void; readonly cancel: () => void } => {
      let inFlight = false, waiting = false, lastAt = Number.NEGATIVE_INFINITY;
      let timer: ReturnType<typeof setTimeout> | null = null;
      const read = (): void => {
        inFlight = true;
        lastAt = Date.now();
        set({ loading: true });
        reader.getWatchActive().then(
          (answer) => {
            if (mine !== generation) return;
            place(answer.invocations, stream);
            set({ loading: false, error: null });
          },
          (err: unknown) => {
            if (mine !== generation) return;
            set({ loading: false, error: err instanceof Error ? err.message : String(err) });
          },
        ).finally(() => {
          inFlight = false;
          if (mine === generation && waiting) { waiting = false; ask(); }
        });
      };
      const ask = (): void => {
        if (mine !== generation) return;
        if (inFlight) { waiting = true; return; }
        if (timer !== null) return;
        const wait = lastAt + WATCH_REREAD_GAP_MS - Date.now();
        if (wait <= 0) { read(); return; }
        timer = setTimeout(() => { timer = null; ask(); }, wait);
      };
      const cancel = (): void => {
        waiting = false;
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }
      };
      return { ask, cancel };
    };

    return {
      ...EMPTY,
      start: (reader, stream) => {
        stopAll();
        const mine = generation;
        const controller = reads(reader, stream, mine);
        request = controller.ask;
        cancelReads = controller.cancel;
        // The first `connected` is skipped only when the socket was up or still opening when the
        // wall mounted: a wall mounted while it was down reads again once it is up.
        let connectedOnce = false, wasDown = false;
        stopGlobal = stream.subscribeGlobal({
          onEvent: (frame) => {
            if (frame.eventType === 'invocation_finished' && frame.invocation_id !== null) {
              ended.add(frame.invocation_id);
              if (ended.size > ENDED_KEPT) { const [oldest] = ended; if (oldest !== undefined) ended.delete(oldest); }
              place(get().agents, stream);
            } else if (frame.eventType === 'invocation_started') {
              request();
            }
          },
          // A question put to the person: the list says which agent waits, even one below the tiles.
          onAttention: () => { request(); },
          // The wall is read once at the start; a reconnect reads it again (what it missed).
          onStateChange: (state) => {
            if (state !== 'connected') { if (state !== 'connecting') wasDown = true; return; }
            if (connectedOnce || wasDown) request();
            connectedOnce = true;
          },
        });
        request();
        return (): void => { if (mine === generation) stopAll(); };
      },
    };
  });
}

export const useWatchWallStore: UseBoundStore<StoreApi<WatchWallState>> = createWatchWallStore();

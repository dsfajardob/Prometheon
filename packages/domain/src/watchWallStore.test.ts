import { describe, expect, it, vi } from 'vitest';
import type { EphemeralEvent, WatchActiveInvocation, WatchActiveResponse } from '@prometheon/contracts';
import type { DurableEventFrame, EventStreamListener } from './eventStreamClient';
import { parseWatchActiveResponse } from './spec003ApiClient';
import { WATCH_WALL_MAX_TILES, appendTail, createWatchWallStore } from './watchWallStore';
import type { WatchWallStream } from './watchWallStore';

const agent = (n: number, session: string): WatchActiveInvocation => ({
  session_id: session, session_title: `Session ${session}`, project_name: 'P',
  running: { invocation_id: `inv_${String(n).padStart(2, '0')}`, node_id: 'dev', agent_id: 'agt', started_at_utc_ms: 1_000 + n },
  agent_name: 'Builder', elapsed_ms: 0,
});

function fakeStream(): WatchWallStream & {
  readonly global: EventStreamListener[];
  readonly open: Map<string, EventStreamListener>;
} {
  const global: EventStreamListener[] = [];
  const open = new Map<string, EventStreamListener>();
  return {
    global, open,
    subscribeGlobal: (listener) => { global.push(listener); return (): void => { global.splice(global.indexOf(listener), 1); }; },
    subscribeInvocation: (id, listener) => { open.set(id, listener); return (): void => { open.delete(id); }; },
  };
}

const flush = (): Promise<void> => new Promise((resolve) => { setTimeout(resolve, 0); });
const frame = (eventType: string, invocationId: string): DurableEventFrame => ({
  seq: 1, ts_utc_ms: 0, session_id: null, run_id: null, turn_id: null, card_id: null, node_id: null,
  invocation_id: invocationId, top_session_id: null, session_path: null, stream: 'session', eventType, event: {},
});
const ephemeral = (invocationId: string, payload: EphemeralEvent['payload']): EphemeralEvent => ({
  seq: 1, ts_utc_ms: 0, invocation_id: invocationId, payload,
});

describe('watch wall store (WALL-01)', () => {
  it('gathers the agents of every session, follows only the first 12 and lists the rest in order', async () => {
    // 14 agents over two sessions, handed out of order.
    const all = Array.from({ length: 14 }, (_, i) => agent(13 - i, i % 2 === 0 ? 'ses_a' : 'ses_b'));
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => Promise.resolve({ invocations: all }));
    const stream = fakeStream();
    const store = createWatchWallStore();
    const stop = store.getState().start({ getWatchActive }, stream);
    await flush();

    const state = store.getState();
    expect(new Set(state.agents.map((a) => a.session_id))).toEqual(new Set(['ses_a', 'ses_b']));
    expect(state.tiles.map((t) => t.running.invocation_id)).toEqual(
      Array.from({ length: WATCH_WALL_MAX_TILES }, (_, i) => `inv_${String(i).padStart(2, '0')}`));
    expect(state.overflow.map((t) => t.running.invocation_id)).toEqual(['inv_12', 'inv_13']);
    expect([...stream.open.keys()].sort()).toEqual(state.tiles.map((t) => t.running.invocation_id));

    // A tile that ends gives its place, and its follow, to the first agent of the list.
    stream.global[0]?.onEvent?.(frame('invocation_finished', 'inv_03'));
    expect(stream.open.has('inv_03')).toBe(false);
    expect(stream.open.has('inv_12')).toBe(true);
    expect(store.getState().overflow.map((t) => t.running.invocation_id)).toEqual(['inv_13']);

    // An agent that starts makes the wall read again.
    stream.global[0]?.onEvent?.(frame('invocation_started', 'inv_99'));
    expect(getWatchActive).toHaveBeenCalledTimes(2);

    stop();
    await flush();
    expect(stream.open.size).toBe(0);
    expect(stream.global).toEqual([]);
    expect(store.getState().agents).toEqual([]);
  });

  it('keeps a growing tail and takes each live frame into its tile', async () => {
    const stream = fakeStream();
    const store = createWatchWallStore();
    store.getState().start({ getWatchActive: () => Promise.resolve({ invocations: [agent(1, 'ses_a')] }) }, stream);
    await flush();
    const live = stream.open.get('inv_01');
    live?.onEphemeral?.(ephemeral('inv_01', { type: 'text_delta', text: 'Reading the ' }));
    live?.onEphemeral?.(ephemeral('inv_01', { type: 'text_delta', text: 'spec\nWriting' }));
    expect(store.getState().tails['inv_01']).toEqual(['Reading the spec', 'Writing']);
    live?.onEphemeral?.(ephemeral('inv_01', {
      type: 'progress', elapsed_ms: 9_000, state: { kind: 'writing' }, last_action: 'Edited a file',
      tightest_limit_ratio: 0.8, tightest_limit: 'time', recent_tool_calls: [],
    }));
    const tile = store.getState().tiles[0];
    expect([tile?.state, tile?.last_action, tile?.elapsed_ms, tile?.tightest_limit_ratio]).toEqual([{ kind: 'writing' }, 'Edited a file', 9_000, 0.8]);
    expect(appendTail(['a'], '\nb\nc\nd', 3)).toEqual(['b', 'c', 'd']);
  });

  it('reads the daemon answer and drops a word it does not know', () => {
    const parsed = parseWatchActiveResponse({
      invocations: [{ ...agent(1, 'ses_a'), state: { kind: 'dreaming' }, tightest_limit: 'moon', elapsed_ms: 5 }],
    });
    expect([parsed.invocations[0]?.state, parsed.invocations[0]?.tightest_limit]).toEqual([null, null]);
  });
});

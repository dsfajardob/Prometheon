import { afterEach, describe, expect, it, vi } from 'vitest';
import type { LiveWorkerState, WatchActiveInvocation, WatchActiveResponse } from '@prometheon/contracts';
import type { DurableEventFrame, EventStreamClient, EventStreamListener } from './eventStreamClient';
import { RUNNING_LINES_REFRESH_MS, createRunningLinesStore, sessionAtWork } from './runningLines';

const agent = (n: number, session: string, state: LiveWorkerState | null = { kind: 'writing' }, lastAction: string | null = null): WatchActiveInvocation => ({
  session_id: session, session_title: `Session ${session}`, project_name: 'P',
  running: { invocation_id: `inv_${String(n)}`, node_id: 'dev', agent_id: 'agt_coder', started_at_utc_ms: 1_000 + n },
  agent_name: 'Coder', elapsed_ms: n * 10, state, last_action: lastAction,
});
const answer = (list: readonly WatchActiveInvocation[]): Promise<WatchActiveResponse> => Promise.resolve({ invocations: [...list] });
const frame = (eventType: string): DurableEventFrame => ({
  seq: 1, ts_utc_ms: 0, session_id: 'ses_a', run_id: null, turn_id: null, card_id: null, node_id: null,
  invocation_id: 'inv_1', top_session_id: null, session_path: null, stream: 'session', eventType, event: {},
});

/** A whole stream client whose every method is a spy (`spies`): only `subscribeGlobal` may be called. */
function spyStream(): EventStreamClient & { readonly global: EventStreamListener[]; readonly spies: Readonly<Record<string, ReturnType<typeof vi.fn>>> } {
  const global: EventStreamListener[] = [];
  const spies = {
    subscribeGlobal: vi.fn((listener: EventStreamListener) => { global.push(listener); return (): void => { global.splice(global.indexOf(listener), 1); }; }),
    subscribeInvocation: vi.fn(() => (): void => {}),
    openSessionStream: vi.fn(),
    follow: vi.fn(), unfollow: vi.fn(),
    getSessionLastSeq: vi.fn(() => 0), getGlobalLastSeq: vi.fn(() => 0), closeAll: vi.fn(),
  };
  return { global, spies, ...spies };
}

afterEach(() => { vi.useRealTimers(); });

describe('running lines reader (UIFIX-LIVE)', () => {
  it('reads the list and listens on the global stream only: no follow, no session stream', async () => {
    vi.useFakeTimers();
    const getWatchActive = vi.fn(() => answer([agent(1, 'ses_a'), agent(2, 'ses_b'), agent(3, 'ses_a')]));
    const stream = spyStream();
    const store = createRunningLinesStore();
    const stop = store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);

    expect(getWatchActive).toHaveBeenCalledTimes(1);
    const { subscribeGlobal, ...others } = stream.spies;
    expect(subscribeGlobal).toHaveBeenCalledTimes(1);
    for (const other of Object.values(others)) expect(other).not.toHaveBeenCalled();
    expect(store.getState().bySession['ses_a']?.map((a) => a.running.invocation_id)).toEqual(['inv_1', 'inv_3']);
    expect(store.getState().loaded).toBe(true);

    stop();
    expect(stream.global).toEqual([]);
    expect(store.getState().bySession).toEqual({});
    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS * 3);
    expect(getWatchActive).toHaveBeenCalledTimes(1);
  });

  it('is shared: a second start joins the running read, which stops when the last one releases', async () => {
    vi.useFakeTimers();
    const getWatchActive = vi.fn(() => answer([agent(1, 'ses_a')]));
    const stream = spyStream();
    const store = createRunningLinesStore();
    const app = store.getState().start({ getWatchActive }, stream);
    const home = store.getState().start({ getWatchActive: vi.fn(() => answer([])) }, spyStream());
    await vi.advanceTimersByTimeAsync(0);
    expect(getWatchActive).toHaveBeenCalledTimes(1);
    expect(stream.spies['subscribeGlobal']).toHaveBeenCalledTimes(1);
    home();
    home();
    expect(Object.keys(store.getState().bySession)).toEqual(['ses_a']);
    app();
    expect([stream.global, store.getState().bySession]).toEqual([[], {}]);
  });

  it('reads again on frames at most once a second, every few seconds while an agent works, and not when none does', async () => {
    vi.useFakeTimers();
    let list = [agent(1, 'ses_a')];
    const getWatchActive = vi.fn(() => answer(list));
    const stream = spyStream();
    const store = createRunningLinesStore();
    store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);

    for (let i = 0; i < 5; i += 1) stream.global[0]?.onEvent?.(frame('turn_progress'));
    await vi.advanceTimersByTimeAsync(999);
    expect(getWatchActive).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(getWatchActive).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(getWatchActive).toHaveBeenCalledTimes(3);

    list = [];
    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(getWatchActive).toHaveBeenCalledTimes(4);
    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS * 3);
    expect(getWatchActive).toHaveBeenCalledTimes(4);
  });

  it('keeps a session array while its line would not change, and remembers the last agents of a session that stopped', async () => {
    vi.useFakeTimers();
    const reads = [
      [agent(1, 'ses_a', { kind: 'writing' }, 'Edit a.css')],
      [{ ...agent(1, 'ses_a', { kind: 'writing' }, 'Edit a.css'), elapsed_ms: 9_999 }],
      [],
    ];
    const getWatchActive = vi.fn(() => answer(reads[getWatchActive.mock.calls.length - 1] ?? []));
    const stream = spyStream();
    const store = createRunningLinesStore();
    store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);
    const first = store.getState().bySession['ses_a'];

    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(getWatchActive).toHaveBeenCalledTimes(2);
    expect(store.getState().bySession['ses_a']).toBe(first);

    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(store.getState().bySession).toEqual({});
    expect(sessionAtWork(store.getState(), ['ses_a'])).toEqual({ agents: first, kept: true });
  });

  it('marks what it holds as old while a read fails or the stream is down, and reads again once it is back', async () => {
    vi.useFakeTimers();
    let fail = false;
    const getWatchActive = vi.fn(() => (fail ? Promise.reject(new Error('offline')) : answer([agent(1, 'ses_a')])));
    const stream = spyStream();
    const store = createRunningLinesStore();
    store.getState().start({ getWatchActive }, stream);
    await vi.advanceTimersByTimeAsync(0);
    expect(sessionAtWork(store.getState(), ['ses_a'])?.kept).toBe(false);

    fail = true;
    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(store.getState().stale).toBe(true);
    expect(sessionAtWork(store.getState(), ['ses_a'])).toMatchObject({ kept: true });

    fail = false;
    stream.global[0]?.onStateChange?.('disconnected');
    await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS);
    expect(store.getState().stale).toBe(true);
    const before = getWatchActive.mock.calls.length;
    stream.global[0]?.onStateChange?.('connected');
    await vi.advanceTimersByTimeAsync(1_000);
    expect(getWatchActive.mock.calls.length).toBeGreaterThan(before);
    expect(store.getState().stale).toBe(false);
  });

  it('names the agents of a session and of the sessions inside it, else the last ones seen there, else nothing', () => {
    const top = agent(5, 'ses_top'), inner = agent(2, 'ses_inner');
    const state = { bySession: { ses_top: [top], ses_inner: [inner] }, lastSeen: { ses_old: [agent(1, 'ses_old')] }, stale: false };
    expect(sessionAtWork(state, ['ses_top', 'ses_inner'])).toEqual({ agents: [inner, top], kept: false });
    expect(sessionAtWork(state, ['ses_old'])).toEqual({ agents: [agent(1, 'ses_old')], kept: true });
    expect(sessionAtWork(state, ['ses_none'])).toBeNull();
  });
});

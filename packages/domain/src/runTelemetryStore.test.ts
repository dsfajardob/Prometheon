import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  InvocationProgressEvent, LiveRunningInvocation, LiveToolCall, SessionId, TokenUsage,
} from '@prometheon/contracts';
import { createEventStreamClient, type EventWebSocketLike } from './eventStreamClient';
import { LIVE_TEXT_KEEP_CHARS, MAX_LIVE_FOLLOWS, chooseLiveFollows, liveElapsedMs, runningInvocationOf } from './liveProgress';
import type { LiveInvocationView, LiveWatchOrder } from './liveProgress';
import { selectLiveUnreachable, useRunTelemetryStore } from './runTelemetryStore';
import { createSpec003ApiClient } from './spec003ApiClient';
import { useSessionStore } from './sessionStore';

class FakeSocket implements EventWebSocketLike {
  readyState = 0;
  readonly sent: string[] = [];
  readonly closeCalls: number[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
  send(data: string): void { this.sent.push(data); }
  close(code?: number): void { this.readyState = 3; this.closeCalls.push(code ?? 0); }
  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  open(): void { this.readyState = 1; for (const l of this.listeners.get('open') ?? []) l({}); }
  emit(frame: unknown): void { for (const l of this.listeners.get('message') ?? []) l({ data: JSON.stringify(frame) }); }
  /** The daemon closes the socket, as it does with 1013 when the client lagged. */
  drop(code: number): void { this.readyState = 3; for (const l of this.listeners.get('close') ?? []) l({ code }); }
  /** The invocations followed now, and the most that were followed at once. */
  follows(): { readonly now: ReadonlySet<string>; readonly peak: number } {
    const now = new Set<string>();
    let peak = 0;
    for (const command of this.sent.map((s): unknown => JSON.parse(s))) {
      if (typeof command !== 'object' || command === null) continue;
      if ('follow' in command && typeof command.follow === 'string') now.add(command.follow);
      if ('unfollow' in command && typeof command.unfollow === 'string') now.delete(command.unfollow);
      peak = Math.max(peak, now.size);
    }
    return { now, peak };
  }
}

const SESSION: SessionId = 'ses_live';
let sockets: FakeSocket[] = [];
const socket = (): FakeSocket => { const s = sockets[0]; if (s === undefined) throw new Error('no socket'); return s; };
// Every watch a test opens ends after it, also when it fails: the store's watches outlive one test.
const opened: Array<() => void> = [];
const watch = (id: string): (() => void) => {
  const release = useRunTelemetryStore.getState().watchLiveInvocation(SESSION, id);
  opened.push(release);
  return release;
};
/** The inspector's watch: pinned. */
const pin = (id: string): (() => void) => {
  const release = useRunTelemetryStore.getState().watchLiveInvocation(SESSION, id, true);
  opened.push(release);
  return release;
};
const view = (id: string): LiveInvocationView | undefined => useRunTelemetryStore.getState().liveByInvocationId[id];
const progress = (id: string, body: InvocationProgressEvent): unknown =>
  ({ seq: 0, ts_utc_ms: 1, invocation_id: id, session_id: SESSION, payload: { type: 'progress', ...body } });
const finished = (seq: number, id: string, body: Readonly<Record<string, unknown>>): unknown =>
  ({ seq, ts_utc_ms: 2, session_id: SESSION, invocation_id: id, payload: { stream: 'session', event: { type: 'invocation_finished', invocation_id: id, run_id: 'run_1', node_id: 'n1', ...body } } });
const started = (seq: number, id: string, scope: Readonly<Record<string, string>>): unknown =>
  ({ seq, ts_utc_ms: 2, session_id: SESSION, invocation_id: id, payload: { stream: 'session', event: { type: 'invocation_started', invocation_id: id, run_id: 'run_1', node_id: 'n1', agent_id: 'agt_1', ...scope } } });
const REPLAY_DONE: unknown = { seq: 0, ts_utc_ms: 3, invocation_id: '', session_id: SESSION, payload: { type: 'replay_done' } };
const delta = (id: string, type: 'text_delta' | 'reasoning_delta' | 'text_so_far' | 'reasoning_so_far', text: string): unknown =>
  ({ seq: 0, ts_utc_ms: 1, invocation_id: id, session_id: SESSION, payload: { type, text } });
const runningNow = (id: string, scope: Readonly<Partial<Pick<LiveRunningInvocation, 'turn_id' | 'card_id' | 'node_id'>>>): LiveRunningInvocation =>
  ({ invocation_id: id, node_id: 'n1', agent_id: 'agt_1', started_at_utc_ms: 1, ...scope });
const running = (): readonly string[] => (useRunTelemetryStore.getState().liveRunningBySession[SESSION] ?? []).map((r) => r.invocationId);
const calls = (from: number, to: number, ok: boolean | null): LiveToolCall[] =>
  Array.from({ length: to - from + 1 }, (_, i) => ({ seq: from + i, name: 'Bash', summary: `step ${String(from + i)}`, ok }));
const TOKENS: TokenUsage = { input_tokens: 120, output_tokens: 30 };

beforeEach(() => {
  sockets = [];
  useSessionStore.getState().setEventStreamClient(createEventStreamClient({
    baseUrl: 'http://127.0.0.1:4321',
    webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
  }));
});

afterEach(() => {
  for (const release of opened.splice(0)) release();
  useSessionStore.getState().reset();
  vi.useRealTimers();
});

describe('useRunTelemetryStore live activity', () => {
  it('follows at most 12 watched runs by invocation, counts the rest, and never prints 0 for tokens not reported', () => {
    const ids = Array.from({ length: 14 }, (_, i) => `inv_${String(i + 1)}`);
    const releases = ids.map(watch);
    socket().open();
    expect(socket().follows().now).toEqual(new Set(ids.slice(0, MAX_LIVE_FOLLOWS)));
    expect(useRunTelemetryStore.getState().liveOverflow).toBe(2);

    const cases: ReadonlyArray<readonly [string, InvocationProgressEvent, TokenUsage | null]> = [
      ['inv_1', { elapsed_ms: 900, telemetry: 'reported', reported_tokens: TOKENS }, TOKENS],
      ['inv_2', { elapsed_ms: 900, telemetry: 'unreported', reported_tokens: { input_tokens: 0, output_tokens: 0 } }, null],
      ['inv_3', { elapsed_ms: 900, telemetry: 'not_reported_until_end' }, null],
      ['inv_4', { elapsed_ms: 900, telemetry: 'reported' }, null],
      ['inv_5', { elapsed_ms: 900, telemetry: 'reported', reported_tokens: null }, null],
      ['inv_6', { elapsed_ms: 900, reported_tokens: TOKENS }, null],
    ];
    for (const [id, frame] of cases) socket().emit(progress(id, frame));
    socket().emit(progress('inv_13', { elapsed_ms: 900, telemetry: 'reported', reported_tokens: TOKENS }));
    for (const [id, , tokens] of cases) expect(view(id)?.tokens, id).toEqual(tokens);
    expect(view('inv_13')).toBeUndefined();

    releases[0]?.();
    expect(socket().follows().now.has('inv_13')).toBe(true);
    expect(useRunTelemetryStore.getState().liveOverflow).toBe(1);
    expect(view('inv_1')).toBeUndefined();
    for (const release of releases) release();
    expect(socket().follows()).toEqual({ now: new Set(), peak: MAX_LIVE_FOLLOWS });
    expect(useRunTelemetryStore.getState().liveOverflow).toBe(0);
    expect(socket().closeCalls).toEqual([1000]);
  });

  it('reads every field of a progress frame, merges tool calls by seq and drops an unknown frame type', () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);
    const release = watch('inv_a');
    const states: string[] = [];
    const probe = useSessionStore.getState().eventStreamClient?.openSessionStream(SESSION, { onStateChange: (s) => states.push(s) });
    socket().open();
    socket().emit(progress('inv_a', {
      state: { kind: 'tool_call', tool_name: 'Bash' }, telemetry: 'incomplete', reported_tokens: TOKENS,
      last_action: 'Bash npm test', elapsed_ms: 2_000, model_turns: 4, tightest_limit_ratio: 0.85, tightest_limit: 'turns',
      active_card_id: 'card_1', recent_tool_calls: calls(1, 8, null), tool_calls_total: 8,
    }));
    expect(view('inv_a')).toMatchObject({
      state: { kind: 'tool_call', tool_name: 'Bash' }, telemetry: 'incomplete', tokens: TOKENS, lastAction: 'Bash npm test',
      elapsedMs: 2_000, receivedAtMs: 10_000, limitRatio: 0.85, limitKind: 'turns', activeCardId: 'card_1', toolCallsTotal: 8,
    });

    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'compaction_started', depth: 2 } });
    vi.setSystemTime(10_600);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 2_700, recent_tool_calls: calls(5, 12, true), tool_calls_total: 40 }));
    socket().emit(progress('inv_a', { elapsed_ms: 1_000, last_action: 'an older picture' }));
    const merged = view('inv_a');
    expect(merged?.toolCalls.map((c) => c.seq)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    expect(merged?.toolCalls.map((c) => c.ok)).toEqual([null, null, null, null, true, true, true, true, true, true, true, true]);
    expect(merged).toMatchObject({ state: { kind: 'thinking' }, telemetry: null, tokens: null, lastAction: null, toolCallsTotal: 40 });
    expect(merged === undefined ? null : liveElapsedMs(merged, 11_600)).toBe(3_700);

    // A minute later a late follow's catch-up comes a little behind the time shown: the time
    // keeps counting on from its pair; a frame ahead of the time shown moves it on.
    vi.setSystemTime(70_600);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 62_300, last_action: 'again' }));
    const again = view('inv_a');
    expect([again?.lastAction, again === undefined ? null : liveElapsedMs(again, 70_600)]).toEqual(['again', 62_700]);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 63_000 }));
    expect(view('inv_a')).toMatchObject({ elapsedMs: 63_000, receivedAtMs: 70_600 });
    // The machine slept two minutes (the daemon's clock stood still): the frame's time is taken.
    vi.setSystemTime(190_600);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 63_500 }));
    expect(view('inv_a')).toMatchObject({ elapsedMs: 63_500, receivedAtMs: 190_600 });
    // A lead of one second keeps counting smoothly.
    vi.setSystemTime(192_600);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 64_500 }));
    expect(view('inv_a')).toMatchObject({ elapsedMs: 63_500, receivedAtMs: 190_600 });

    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'progress', elapsed_ms: 64_000, state: { kind: 'compacting' } } });
    expect(view('inv_a')?.state).toBeNull();
    expect(states).toEqual(['connecting', 'connected']);
    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'progress', elapsed_ms: 'soon' } });
    expect(states.at(-1)).toBe('error');
    probe?.close();
    release();
  });

  it('ends a follow and its picture on invocation_finished, and a follow when the last view of it leaves the screen', () => {
    const graphA = watch('inv_a'), inspectorA = watch('inv_a'), graphB = watch('inv_b');
    socket().open();
    expect(socket().sent.filter((s) => s === '{"follow":"inv_a"}')).toHaveLength(1);
    socket().emit(progress('inv_a', { elapsed_ms: 1_000, telemetry: 'reported', reported_tokens: TOKENS }));
    socket().emit(progress('inv_b', { elapsed_ms: 1_000, telemetry: 'reported', reported_tokens: TOKENS }));
    expect(view('inv_a')?.tokens).toEqual(TOKENS);
    socket().emit(finished(1, 'inv_a', { succeeded: false, duration_ms: 4_200, error_class: 'cancelled' }));
    expect(socket().follows().now).toEqual(new Set(['inv_b']));
    expect(view('inv_a')).toBeUndefined();
    socket().emit(progress('inv_a', { elapsed_ms: 1_500, last_action: 'after the end' }));
    expect(view('inv_a')).toBeUndefined();

    graphA();
    inspectorA();
    inspectorA();
    expect(view('inv_b')?.tokens).toEqual(TOKENS);
    graphB();
    graphB();
    expect(socket().sent.filter((s) => s.startsWith('{"unfollow"'))).toEqual(['{"unfollow":"inv_a"}', '{"unfollow":"inv_b"}']);
    expect(socket().closeCalls).toEqual([1000]);
  });
});

describe('useRunTelemetryStore, the daemon away (LIVE)', () => {
  const away = (): boolean => selectLiveUnreachable(SESSION)(useRunTelemetryStore.getState());
  const REPLAY_OVER: unknown = { seq: 0, ts_utc_ms: 3, invocation_id: '', session_id: SESSION, payload: { type: 'replay_done' } };
  beforeEach(() => {
    vi.useFakeTimers();
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', reconnectBaseDelayMs: 300,
      webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
    }));
  });

  it('says nothing for a drop that reconnects within the second, says it at once when an attempt fails or after a second away, and stops at the next frame', () => {
    opened.push(useRunTelemetryStore.getState().watchLiveSession(SESSION));
    const last = (): FakeSocket | undefined => sockets.at(-1);
    last()?.open();
    // A quick reconnect: the frame after it comes within the second.
    last()?.drop(1006);
    vi.advanceTimersByTime(300);
    last()?.open();
    last()?.emit(REPLAY_OVER);
    vi.advanceTimersByTime(2_000);
    expect([sockets.length, away()]).toEqual([2, false]);
    // An attempt that fails says it at once, before the second is over.
    last()?.drop(1006);
    vi.advanceTimersByTime(300);
    last()?.drop(1006);
    expect([sockets.length, away()]).toEqual([3, true]);
    vi.advanceTimersByTime(600);
    last()?.open();
    last()?.emit(REPLAY_OVER);
    expect(away()).toBe(false);
    // Away a whole second with no attempt over yet: said then, not before.
    last()?.drop(1006);
    vi.advanceTimersByTime(999);
    expect(away()).toBe(false);
    vi.advanceTimersByTime(1);
    expect(away()).toBe(true);
  });
});

describe('useRunTelemetryStore live sources (LIVE-06)', () => {
  it('puts a pinned watch first, so the invocation open in the inspector always holds one of the follows', () => {
    const w = (invocationId: string, order: number, pinned = false, ended = false): LiveWatchOrder => ({ invocationId, order, pinned, ended });
    const cases: ReadonlyArray<readonly [string, readonly LiveWatchOrder[], readonly string[], number]> = [
      ['the earliest watched win', [w('a', 1), w('b', 2), w('c', 3)], ['a', 'b'], 1],
      ['a pin beats the order of arrival', [w('a', 1), w('b', 2), w('c', 3, true)], ['c', 'a'], 1],
      ['an ended pin needs no place', [w('a', 1), w('b', 2), w('c', 3, true, true)], ['a', 'b'], 0],
    ];
    for (const [label, watches, followed, overflow] of cases) expect(chooseLiveFollows(watches, 2), label).toEqual({ followed, overflow });

    const ids = Array.from({ length: MAX_LIVE_FOLLOWS }, (_, i) => `inv_${String(i + 1)}`);
    ids.forEach((id) => watch(id));
    socket().open();
    const inspector = pin('inv_13');
    expect(socket().follows().now.has('inv_13')).toBe(true);
    expect(socket().follows().now.has('inv_12')).toBe(false);
    expect(socket().follows().peak).toBe(MAX_LIVE_FOLLOWS);
    expect(useRunTelemetryStore.getState().liveOverflow).toBe(1);
    inspector();
    expect(socket().follows().now).toEqual(new Set(ids));
  });

  it('folds answer and reasoning of a pinned watch only, from the first word and never twice, keeps the newest 64 K of each, and drops them with the last pinned watch', async () => {
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', reconnectBaseDelayMs: 0,
      webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
    }));
    const graph = watch('inv_a');
    socket().open();
    const text = (): unknown => useRunTelemetryStore.getState().liveTextByInvocationId['inv_a'];
    socket().emit(delta('inv_a', 'text_delta', 'Written before '));
    expect(text()).toBeUndefined();
    // The node on screen follows already: the inspector's pin follows anew, and the daemon's
    // catch-up (the text so far, then the newest picture) starts the answer at its first word.
    const inspector = pin('inv_a');
    expect(socket().sent.slice(-2)).toEqual(['{"unfollow":"inv_a"}', '{"follow":"inv_a"}']);
    socket().emit(delta('inv_a', 'text_so_far', 'Written before the pin'));
    socket().emit(progress('inv_a', { elapsed_ms: 1_000 }));
    socket().emit(delta('inv_a', 'text_delta', ', then more.'));
    expect(text()).toEqual({ text: 'Written before the pin, then more.', reasoning: '' });

    // A reconnect follows again and the daemon sends the text so far once more: it is there once.
    socket().drop(1006);
    await vi.waitFor(() => { expect(sockets).toHaveLength(2); });
    sockets[1]?.open();
    expect(sockets[1]?.sent).toEqual(['{"follow":"inv_a"}']);
    sockets[1]?.emit(delta('inv_a', 'text_so_far', 'Written before the pin, then more.'));
    expect(text()).toEqual({ text: 'Written before the pin, then more.', reasoning: '' });
    sockets[1]?.drop(1006);
    await vi.waitFor(() => { expect(sockets).toHaveLength(3); });
    sockets[2]?.open();
    sockets.splice(0, 2);

    socket().emit(delta('inv_a', 'reasoning_delta', 'Check the layout'));
    socket().emit(delta('inv_a', 'text_delta', 'x'.repeat(LIVE_TEXT_KEEP_CHARS)));
    socket().emit(delta('inv_a', 'text_delta', 'END'));
    const kept = useRunTelemetryStore.getState().liveTextByInvocationId['inv_a'];
    expect(kept?.reasoning).toBe('Check the layout');
    expect(kept?.text.length).toBe(LIVE_TEXT_KEEP_CHARS);
    expect([kept?.text.startsWith('…'), kept?.text.endsWith('xxEND')]).toEqual([true, true]);
    inspector();
    expect(text()).toBeUndefined();
    expect(socket().follows().now).toEqual(new Set(['inv_a']));
    graph();
  });

  it('holds the text once when two follows are answered after one reset, and adds a live delta after them', () => {
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', reconnectBaseDelayMs: 0,
      webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
    }));
    watch('inv_a');
    socket().open();
    // A drawer mounted twice (the dev server) pins, lets go and pins again: two follows, two answers.
    pin('inv_a')();
    pin('inv_a');
    for (let answer = 0; answer < 2; answer += 1) {
      socket().emit(delta('inv_a', 'reasoning_so_far', 'Plan the layout. '));
      socket().emit(delta('inv_a', 'text_so_far', 'The first sentence. '));
    }
    socket().emit(delta('inv_a', 'text_delta', 'Then more.'));
    expect(useRunTelemetryStore.getState().liveTextByInvocationId['inv_a']).toEqual({ text: 'The first sentence. Then more.', reasoning: 'Plan the layout. ' });
  });

  it('asks what runs now on every socket, after a restart too, takes no replayed start, and clears the list when the daemon cannot be reached', async () => {
    const listRunningInvocations = vi.fn(async (): Promise<LiveRunningInvocation[]> => [
      runningNow('inv_a', { turn_id: 'trn_1' }), runningNow('inv_b', { card_id: 'crd_1', node_id: 'n2' }),
    ]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations });
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', laggedReconnectDelayMs: 0, reconnectBaseDelayMs: 0, maxReconnectAttempts: 1,
      webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
    }));
    const release = useRunTelemetryStore.getState().watchLiveSession(SESSION);
    opened.push(release);
    socket().open();
    socket().emit(REPLAY_DONE);
    await vi.waitFor(() => { expect(running()).toEqual(['inv_a', 'inv_b']); });
    expect(listRunningInvocations).toHaveBeenCalledWith(SESSION);
    const list = useRunTelemetryStore.getState().liveRunningBySession[SESSION] ?? [];
    expect([
      runningInvocationOf(list, { turnId: 'trn_1', agentId: 'agt_1' }), runningInvocationOf(list, { cardId: 'crd_1' }),
      runningInvocationOf(list, { turnId: 'trn_9', refs: new Set(['n2']) }), runningInvocationOf(list, { turnId: 'trn_9', agentId: 'agt_1' }),
    ]).toEqual(['inv_a', 'inv_b', 'inv_b', null]);

    // The daemon restarted: both runs died with it and no end of theirs ever comes. The new
    // socket replays the start of one; the daemon names none.
    listRunningInvocations.mockResolvedValueOnce([]);
    socket().drop(1006);
    await vi.waitFor(() => { expect(sockets).toHaveLength(2); });
    sockets[1]?.open();
    sockets[1]?.emit(started(1, 'inv_a', { turn_id: 'trn_1' }));
    expect(listRunningInvocations).toHaveBeenCalledTimes(1);
    sockets[1]?.emit(REPLAY_DONE);
    expect(listRunningInvocations).toHaveBeenCalledTimes(2);
    await vi.waitFor(() => { expect(running()).toEqual([]); });
    sockets[1]?.emit(started(4, 'inv_c', { turn_id: 'trn_1' }));
    expect(running()).toEqual(['inv_c']);

    // After a lag the list is read again; a failed read is asked once more, and without either
    // the events go on.
    listRunningInvocations.mockRejectedValueOnce(new Error('503')).mockRejectedValueOnce(new Error('503'));
    sockets[1]?.drop(1013);
    await vi.waitFor(() => { expect(sockets).toHaveLength(3); });
    sockets[2]?.open();
    sockets[2]?.emit(REPLAY_DONE);
    await vi.waitFor(() => { expect(listRunningInvocations).toHaveBeenCalledTimes(4); });
    sockets[2]?.emit(started(5, 'inv_d', { turn_id: 'trn_1' }));
    sockets[2]?.emit(finished(6, 'inv_c', { succeeded: true }));
    expect(running()).toEqual(['inv_d']);

    // The daemon cannot be reached: nothing is known to run.
    sockets[2]?.drop(1006);
    await vi.waitFor(() => { expect(sockets).toHaveLength(4); });
    sockets[3]?.drop(1006);
    expect(running()).toEqual([]);
    release();
    expect(useRunTelemetryStore.getState().liveRunningBySession).toEqual({});
  });

  it('reads what runs now once the replay is over: a start stored before the replay mark is in the list, each socket reads once, an answer after the close is dropped', async () => {
    let stored: LiveRunningInvocation[] = [];
    const listRunningInvocations = vi.fn(async (): Promise<LiveRunningInvocation[]> => stored);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations });
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', reconnectBaseDelayMs: 0,
      webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
    }));
    opened.push(useRunTelemetryStore.getState().watchLiveSession(SESSION));
    socket().open();
    // Stored after the socket opened and before the daemon took its replay mark: it is replayed.
    stored = [runningNow('inv_mid', {})];
    socket().emit(started(1, 'inv_mid', {}));
    expect(listRunningInvocations).not.toHaveBeenCalled();
    socket().emit(REPLAY_DONE);
    await vi.waitFor(() => { expect(running()).toEqual(['inv_mid']); });

    let answer: (list: LiveRunningInvocation[]) => void = () => {};
    listRunningInvocations.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    socket().drop(1006);
    await vi.waitFor(() => { expect(sockets).toHaveLength(2); });
    sockets[1]?.open();
    sockets[1]?.emit(REPLAY_DONE);
    expect(listRunningInvocations).toHaveBeenCalledTimes(2);
    sockets[1]?.drop(1006);
    answer([]);
    await new Promise((resolve) => { setTimeout(resolve, 0); });
    expect(running()).toEqual(['inv_mid']);
    await vi.waitFor(() => { expect(sockets).toHaveLength(3); });
    stored = [];
    sockets[2]?.open();
    sockets[2]?.emit(REPLAY_DONE);
    expect(listRunningInvocations).toHaveBeenCalledTimes(3);
    await vi.waitFor(() => { expect(running()).toEqual([]); });
  });

  it('a session watch that joins an open socket reads what runs now and takes the starts that follow', async () => {
    const listRunningInvocations = vi.fn(async (): Promise<LiveRunningInvocation[]> => [runningNow('inv_a', {})]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations });
    const screen = useSessionStore.getState().eventStreamClient?.openSessionStream(SESSION, {});
    socket().open();
    socket().emit(started(1, 'inv_old', {}));
    socket().emit(REPLAY_DONE);
    const release = useRunTelemetryStore.getState().watchLiveSession(SESSION);
    opened.push(release);
    await vi.waitFor(() => { expect(running()).toEqual(['inv_a']); });
    socket().emit(started(2, 'inv_b', {}));
    expect(running()).toEqual(['inv_a', 'inv_b']);
    expect(listRunningInvocations).toHaveBeenCalledTimes(1);
    screen?.close();
  });

  it('shows the work run of an agent where a consult of the same agent runs too, the newest among equals', async () => {
    let seq = 0;
    const work = (id: string, kind?: 'work' | 'consult'): unknown => { seq += 1; return started(seq, id, { turn_id: 'trn_1', ...(kind === undefined ? {} : { kind }) }); };
    const cases: ReadonlyArray<readonly [string, readonly unknown[], string]> = [
      ['a consult after the work run', [work('inv_w', 'work'), work('inv_c', 'consult')], 'inv_w'],
      ['a consult before the work run', [work('inv_c', 'consult'), work('inv_w', 'work')], 'inv_w'],
      ['a kind not said counts as work', [work('inv_old'), work('inv_c', 'consult')], 'inv_old'],
      ['two consults: the newest', [work('inv_c1', 'consult'), work('inv_c2', 'consult')], 'inv_c2'],
      ['two work runs: the newest', [work('inv_w1', 'work'), work('inv_w2', 'work')], 'inv_w2'],
    ];
    for (const [label, frames, expected] of cases) {
      const release = useRunTelemetryStore.getState().watchLiveSession(SESSION);
      opened.push(release);
      const live = sockets.at(-1);
      live?.open();
      live?.emit(REPLAY_DONE);
      for (const frame of frames) live?.emit(frame);
      const list = useRunTelemetryStore.getState().liveRunningBySession[SESSION] ?? [];
      const picked = [
        runningInvocationOf(list, { turnId: 'trn_1', agentId: 'agt_1' }), runningInvocationOf(list, { turnId: 'trn_1', refs: new Set(['n1']) }),
      ];
      expect(picked, label).toEqual([expected, expected]);
      release();
    }
    const listRunningInvocations = vi.fn(async (): Promise<LiveRunningInvocation[]> => [
      runningNow('inv_w', { turn_id: 'trn_1' }), { ...runningNow('inv_c', { turn_id: 'trn_1' }), kind: 'consult' },
    ]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations });
    opened.push(useRunTelemetryStore.getState().watchLiveSession(SESSION));
    sockets.at(-1)?.open();
    sockets.at(-1)?.emit(REPLAY_DONE);
    await vi.waitFor(() => { expect(running()).toEqual(['inv_w', 'inv_c']); });
    const read = useRunTelemetryStore.getState().liveRunningBySession[SESSION] ?? [];
    expect(runningInvocationOf(read, { turnId: 'trn_1', agentId: 'agt_1' })).toBe('inv_w');
  });

  it('lays the starts and ends that come while the daemon is asked over its answer, in order', async () => {
    const cases: ReadonlyArray<readonly [string, readonly string[], readonly unknown[], readonly string[]]> = [
      ['an end is not undone', ['inv_old'], [finished(1, 'inv_old', { succeeded: true })], []],
      ['a start is not lost', [], [started(1, 'inv_new', {})], ['inv_new']],
      ['a start the answer names stays once', ['inv_new', 'inv_old'], [started(1, 'inv_new', {})], ['inv_old', 'inv_new']],
      ['a start and its end leave nothing', [], [started(1, 'inv_x', {}), finished(2, 'inv_x', { succeeded: true })], []],
    ];
    for (const [label, answer, inFlight, expected] of cases) {
      let answerRead: (list: LiveRunningInvocation[]) => void = () => {};
      const listRunningInvocations = vi.fn(() => new Promise<LiveRunningInvocation[]>((resolve) => { answerRead = resolve; }));
      useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listRunningInvocations });
      const release = useRunTelemetryStore.getState().watchLiveSession(SESSION);
      const live = sockets.at(-1);
      live?.open();
      expect(listRunningInvocations, label).not.toHaveBeenCalled();
      live?.emit(REPLAY_DONE);
      for (const frame of inFlight) live?.emit(frame);
      answerRead(answer.map((id) => runningNow(id, {})));
      await new Promise((resolve) => { setTimeout(resolve, 0); });
      expect(running(), label).toEqual(expected);
      release();
    }
  });
});

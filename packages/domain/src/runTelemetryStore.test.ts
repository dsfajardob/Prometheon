import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  InvocationProgressEvent, LiveToolCall, SessionId, TelemetryReportingState, TokenUsage,
} from '@prometheon/contracts';
import { createEventStreamClient, type EventWebSocketLike } from './eventStreamClient';
import { MAX_LIVE_FOLLOWS, liveElapsedMs, liveTelemetryAtEnd } from './liveProgress';
import type { LiveInvocationView } from './liveProgress';
import { useRunTelemetryStore } from './runTelemetryStore';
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
const view = (id: string): LiveInvocationView | undefined => useRunTelemetryStore.getState().liveByInvocationId[id];
const progress = (id: string, body: InvocationProgressEvent): unknown =>
  ({ seq: 0, ts_utc_ms: 1, invocation_id: id, session_id: SESSION, payload: { type: 'progress', ...body } });
const finished = (seq: number, id: string, body: Readonly<Record<string, unknown>>): unknown =>
  ({ seq, ts_utc_ms: 2, session_id: SESSION, invocation_id: id, payload: { stream: 'session', event: { type: 'invocation_finished', invocation_id: id, run_id: 'run_1', node_id: 'n1', ...body } } });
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
      elapsedMs: 2_000, receivedAtMs: 10_000, modelTurns: 4, limitRatio: 0.85, limitKind: 'turns', activeCardId: 'card_1',
      toolCallsTotal: 8, end: null,
    });

    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'compaction_started', depth: 2 } });
    vi.setSystemTime(10_600);
    socket().emit(progress('inv_a', { state: { kind: 'thinking' }, elapsed_ms: 2_500, recent_tool_calls: calls(5, 12, true), tool_calls_total: 40 }));
    socket().emit(progress('inv_a', { elapsed_ms: 1_000, last_action: 'an older picture' }));
    const merged = view('inv_a');
    expect(merged?.toolCalls.map((c) => c.seq)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    expect(merged?.toolCalls.map((c) => c.ok)).toEqual([null, null, null, null, true, true, true, true, true, true, true, true]);
    expect(merged).toMatchObject({ state: { kind: 'thinking' }, telemetry: null, tokens: null, lastAction: null, toolCallsTotal: 40 });
    expect(merged === undefined ? null : liveElapsedMs(merged, 11_600)).toBe(3_500);

    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'progress', elapsed_ms: 3_000, state: { kind: 'compacting' } } });
    expect(view('inv_a')?.state).toBeNull();
    expect(states).toEqual(['connecting', 'connected']);
    socket().emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', payload: { type: 'progress', elapsed_ms: 'soon' } });
    expect(states.at(-1)).toBe('error');
    probe?.close();
    release();
  });

  it('ends a follow on invocation_finished and when the last view of it leaves the screen', () => {
    const atEnd: ReadonlyArray<readonly [boolean, boolean, TelemetryReportingState]> = [
      [false, false, 'unreported'], [true, false, 'unreported'], [false, true, 'reported'], [true, true, 'incomplete'],
    ];
    for (const [cut, anyUsage, state] of atEnd) expect(liveTelemetryAtEnd(cut, anyUsage)).toBe(state);

    const graphA = watch('inv_a'), inspectorA = watch('inv_a'), graphB = watch('inv_b');
    socket().open();
    expect(socket().sent.filter((s) => s === '{"follow":"inv_a"}')).toHaveLength(1);
    socket().emit(progress('inv_a', { elapsed_ms: 1_000, telemetry: 'reported', reported_tokens: TOKENS }));
    socket().emit(finished(1, 'inv_a', { succeeded: false, duration_ms: 4_200, error_class: 'cancelled' }));
    expect(socket().follows().now).toEqual(new Set(['inv_b']));
    socket().emit(progress('inv_a', { elapsed_ms: 1_500, last_action: 'after the end' }));
    const atRest = view('inv_a');
    expect(atRest).toMatchObject({ end: { succeeded: false, durationMs: 4_200, errorClass: 'cancelled' }, telemetry: 'incomplete', tokens: TOKENS, lastAction: null });
    expect(atRest === undefined ? null : liveElapsedMs(atRest, 99_999)).toBe(4_200);

    graphA();
    expect(view('inv_a')).toBeDefined();
    inspectorA();
    inspectorA();
    expect(view('inv_a')).toBeUndefined();
    graphB();
    graphB();
    expect(socket().sent.filter((s) => s.startsWith('{"unfollow"'))).toEqual(['{"unfollow":"inv_a"}', '{"unfollow":"inv_b"}']);
    expect(socket().closeCalls).toEqual([1000]);
  });
});

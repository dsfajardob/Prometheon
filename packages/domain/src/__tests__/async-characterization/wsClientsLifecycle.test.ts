import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  EphemeralEvent,
  EphemeralPayload,
  PluginRunBatchEvent,
  RunEvent,
  SessionId,
  TurnId,
} from '@prometheon/contracts';
import { createFlowApiClient } from '../../apiClient';
import { subscribeChatStream } from '../../builderApiClient';
import type { BuilderStreamFrame, BuilderWebSocketLike } from '../../builderApiClient';
import {
  OFFLINE_GRACE_MS,
  selectOfflineReason,
  selectRetrySeconds,
  selectVersionMismatch,
  useConnectionStore,
} from '../../connectionStore';
import { WS_CLOSE_CODE_LAGGED, createEventStreamClient } from '../../eventStreamClient';
import type { DurableEventFrame, EventWebSocketLike } from '../../eventStreamClient';
import { createPluginHostApiClient } from '../../pluginHostApiClient';
import type { WebSocketConnectionState } from '../../runTelemetryStore';
import { createSpec003ApiClient } from '../../spec003ApiClient';
import type { SessionEventFrame } from '../../spec003ApiClient';

class FakeEventSocket implements EventWebSocketLike {
  readonly url: string;
  readyState = 0;
  readonly sent: string[] = [];
  readonly closeCalls: Array<{ readonly code: number | undefined; readonly reason: string | undefined }> = [];
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();

  constructor(url: string) {
    this.url = url;
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(code?: number, reason?: string): void {
    this.readyState = 3;
    this.closeCalls.push({ code, reason });
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    const bucket = this.listeners.get(type) ?? new Set<(event: unknown) => void>();
    bucket.add(listener);
    this.listeners.set(type, bucket);
  }

  emitOpen(): void {
    this.readyState = 1;
    this.dispatch('open', {});
  }

  emitRawMessage(data: unknown): void {
    this.dispatch('message', { data });
  }

  emitMessage(frame: unknown): void {
    this.emitRawMessage(JSON.stringify(frame));
  }

  emitError(): void {
    this.dispatch('error', {});
  }

  emitClose(code?: number, reason?: string): void {
    this.readyState = 3;
    this.dispatch('close', {
      ...(code !== undefined ? { code } : {}),
      ...(reason !== undefined ? { reason } : {}),
    });
  }

  listenerCount(type?: string): number {
    if (type !== undefined) return this.listeners.get(type)?.size ?? 0;
    let total = 0;
    for (const bucket of this.listeners.values()) total += bucket.size;
    return total;
  }

  private dispatch(type: string, event: unknown): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) listener(event);
  }
}

class FakeGlobalWebSocket extends FakeEventSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static instances: FakeGlobalWebSocket[] = [];

  constructor(url: string) {
    super(url);
    FakeGlobalWebSocket.instances.push(this);
  }
}

function makeDurableFrame(
  seq: number,
  sessionId: SessionId,
  event: Readonly<Record<string, unknown>>,
  turnId?: TurnId,
): Record<string, unknown> {
  return {
    seq,
    ts_utc_ms: 1_700_000_000_000 + seq,
    session_id: sessionId,
    ...(turnId !== undefined ? { turn_id: turnId } : {}),
    payload: { stream: 'session', event },
  };
}

function makeEphemeralFrame(
  invocationId: string,
  payload: EphemeralPayload,
  sessionId?: SessionId,
): Record<string, unknown> {
  return {
    seq: 0,
    ts_utc_ms: 1_700_000_000_500,
    invocation_id: invocationId,
    ...(sessionId !== undefined ? { session_id: sessionId } : {}),
    payload,
  };
}

const originalWebSocket = globalThis.WebSocket;

function stubGlobalWebSocket(): void {
  FakeGlobalWebSocket.instances = [];
  Object.defineProperty(globalThis, 'WebSocket', {
    value: FakeGlobalWebSocket,
    configurable: true,
    writable: true,
  });
}

afterEach(() => {
  Object.defineProperty(globalThis, 'WebSocket', {
    value: originalWebSocket,
    configurable: true,
    writable: true,
  });
  FakeGlobalWebSocket.instances = [];
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('Phase 3 characterization — EventStreamClient ordering, isolation, lag 1013 & teardown', () => {
  it('preserves arrival order across sessions on /ws/global, deduplicates per session, and reconnects at the minimum cursor', () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      reconnectBaseDelayMs: 50,
      reconnectMaxDelayMs: 400,
      laggedReconnectDelayMs: 15,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    const delivered: Array<{ readonly sessionId: string | null; readonly seq: number; readonly type: string }> = [];
    const stop = client.subscribeGlobal({
      onEvent: (frame: DurableEventFrame): void => {
        delivered.push({ sessionId: frame.session_id, seq: frame.seq, type: frame.eventType });
      },
    });

    const first = sockets[0];
    expect(first?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1');
    first?.emitOpen();

    // Session A at high seq (50, 51) interleaved with Session B at low seq (2, 3): neither drops the other.
    first?.emitMessage(makeDurableFrame(50, 'ses_alpha', { type: 'session_started' }));
    first?.emitMessage(makeDurableFrame(2, 'ses_beta', { type: 'session_started' }));
    first?.emitMessage(makeDurableFrame(50, 'ses_alpha', { type: 'session_started' })); // duplicate A
    first?.emitMessage(makeDurableFrame(1, 'ses_beta', { type: 'session_started' })); // stale B (< 2)
    first?.emitMessage(makeDurableFrame(51, 'ses_alpha', { type: 'turn_started', turn_id: 'trn_a1' }, 'trn_a1'));
    first?.emitMessage(makeDurableFrame(3, 'ses_beta', { type: 'turn_started', turn_id: 'trn_b1' }, 'trn_b1'));

    expect(delivered).toEqual([
      { sessionId: 'ses_alpha', seq: 50, type: 'session_started' },
      { sessionId: 'ses_beta', seq: 2, type: 'session_started' },
      { sessionId: 'ses_alpha', seq: 51, type: 'turn_started' },
      { sessionId: 'ses_beta', seq: 3, type: 'turn_started' },
    ]);

    // Disconnect and reconnect: global cursor picks min(51, 3) = 3 so no session misses events.
    first?.emitClose(1006);
    vi.advanceTimersByTime(50);
    const second = sockets[1];
    expect(second?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1&since_seq=3');
    second?.emitOpen();

    // Replayed frames already seen for each session are deduplicated; new ones pass in order.
    second?.emitMessage(makeDurableFrame(51, 'ses_alpha', { type: 'turn_started', turn_id: 'trn_a1' }, 'trn_a1'));
    second?.emitMessage(makeDurableFrame(3, 'ses_beta', { type: 'turn_started', turn_id: 'trn_b1' }, 'trn_b1'));
    second?.emitMessage(makeDurableFrame(4, 'ses_beta', { type: 'turn_finished', turn_id: 'trn_b1', status: 'Done' }, 'trn_b1'));
    second?.emitMessage(makeDurableFrame(52, 'ses_alpha', { type: 'session_paused' }));

    expect(delivered.slice(4)).toEqual([
      { sessionId: 'ses_beta', seq: 4, type: 'turn_finished' },
      { sessionId: 'ses_alpha', seq: 52, type: 'session_paused' },
    ]);

    stop();
    expect(second?.closeCalls).toEqual([{ code: 1000, reason: undefined }]);
  });

  it('handles lagged close code 1013 on both session and global streams with tail=true resync and follow replay', () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      reconnectBaseDelayMs: 500,
      laggedReconnectDelayMs: 25,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    const laggedCalls: number[] = [];
    const retries: Array<{ readonly delayMs: number; readonly cause: 'lost' | 'lagged' }> = [];
    const openedReplays: boolean[] = [];
    const seqs: number[] = [];

    const handle = client.openSessionStream('ses_lag_contract', {
      onEvent: (frame): void => { seqs.push(frame.seq); },
      onLagged: (lastSeq): void => { laggedCalls.push(lastSeq); },
      onRetryScheduled: (delayMs, cause): void => { retries.push({ delayMs, cause }); },
      onOpened: (replayed): void => { openedReplays.push(replayed); },
    });
    handle.follow('inv_keep');

    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurableFrame(9, 'ses_lag_contract', { type: 'round_started', round: 1 }));
    expect(sockets[0]?.sent).toEqual(['{"follow":"inv_keep"}']);

    // Lagged close 1013 uses laggedReconnectDelayMs (25ms), resets cursor, and reconnects at ?tail=true.
    sockets[0]?.emitClose(WS_CLOSE_CODE_LAGGED, 'subscriber lagged');
    expect(laggedCalls).toEqual([9]);
    expect(retries).toEqual([{ delayMs: 25, cause: 'lagged' }]);
    expect(handle.getLastSeq()).toBe(0);

    vi.advanceTimersByTime(24);
    expect(sockets).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(2);
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_lag_contract?tail=true');

    sockets[1]?.emitOpen();
    expect(openedReplays).toEqual([false, false]);
    expect(sockets[1]?.sent).toEqual(['{"follow":"inv_keep"}']);

    // Live events after tail resumption are delivered and deduplicated normally.
    sockets[1]?.emitMessage(makeDurableFrame(500, 'ses_lag_contract', { type: 'turn_started', turn_id: 'trn_5' }, 'trn_5'));
    sockets[1]?.emitMessage(makeDurableFrame(500, 'ses_lag_contract', { type: 'turn_started', turn_id: 'trn_5' }, 'trn_5'));
    expect(seqs).toEqual([9, 500]);

    // Subsequent ordinary drop (1006) resumes with ?since_seq=500 (not ?tail=true).
    sockets[1]?.emitClose(1006);
    vi.advanceTimersByTime(500);
    expect(sockets[2]?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_lag_contract?since_seq=500');
    sockets[2]?.emitOpen();
    expect(openedReplays).toEqual([false, false, true]);

    // Global lagged 1013 reconnects with ?attention=1&tail=true.
    const globalLagged: number[] = [];
    const stopGlobal = client.subscribeGlobal({ onLagged: (lastSeq): void => { globalLagged.push(lastSeq); } });
    const g0 = sockets[3];
    expect(g0?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1');
    g0?.emitOpen();
    g0?.emitMessage(makeDurableFrame(42, 'ses_other', { type: 'session_started' }));
    g0?.emitClose(WS_CLOSE_CODE_LAGGED);
    expect(globalLagged).toEqual([42]);
    vi.advanceTimersByTime(25);
    expect(sockets[4]?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1&tail=true');

    handle.close();
    stopGlobal();
  });

  it('isolates concurrent session streams, cancels pending reconnect timers on closeAll, and ignores post-close frames', () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      reconnectBaseDelayMs: 50,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    const eventsA: number[] = [];
    const eventsB: number[] = [];
    const ephA: EphemeralEvent[] = [];
    const ephB: EphemeralEvent[] = [];

    const handleA = client.openSessionStream('ses_a', {
      onEvent: (f): void => { eventsA.push(f.seq); },
      onEphemeral: (e): void => { ephA.push(e); },
    });
    const handleB = client.openSessionStream('ses_b', {
      onEvent: (f): void => { eventsB.push(f.seq); },
      onEphemeral: (e): void => { ephB.push(e); },
    });

    expect(sockets).toHaveLength(2);
    sockets[0]?.emitOpen();
    sockets[1]?.emitOpen();

    sockets[0]?.emitMessage(makeDurableFrame(1, 'ses_a', { type: 'session_started' }));
    sockets[1]?.emitMessage(makeDurableFrame(1, 'ses_b', { type: 'session_started' }));
    sockets[1]?.emitMessage(makeEphemeralFrame('inv_b', { type: 'text_delta', text: 'only-b' }, 'ses_b'));

    expect(eventsA).toEqual([1]);
    expect(eventsB).toEqual([1]);
    expect(ephA).toEqual([]);
    expect(ephB).toHaveLength(1);

    // Drop session A so a reconnect timer is queued, then closeAll before timer fires.
    sockets[0]?.emitClose(1006);
    client.closeAll();
    vi.advanceTimersByTime(10_000);
    // No reconnect socket opened after closeAll.
    expect(sockets).toHaveLength(2);

    // Late frames arriving on stale sockets after closeAll are ignored.
    sockets[0]?.emitMessage(makeDurableFrame(2, 'ses_a', { type: 'session_paused' }));
    sockets[1]?.emitMessage(makeDurableFrame(2, 'ses_b', { type: 'session_paused' }));
    expect(eventsA).toEqual([1]);
    expect(eventsB).toEqual([1]);

    // Closing already-closed handles is idempotent.
    handleA.close();
    handleB.close();
  });

  it('drops unknown ephemeral payload types without erroring, and surfaces malformed JSON via onError', () => {
    const sockets: FakeEventSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    const states: WebSocketConnectionState[] = [];
    const errors: Error[] = [];
    const ephemerals: EphemeralEvent[] = [];
    const handle = client.openSessionStream('ses_parse', {
      onStateChange: (s): void => { states.push(s); },
      onError: (e): void => { errors.push(e); },
      onEphemeral: (e): void => { ephemerals.push(e); },
    });

    sockets[0]?.emitOpen();
    // Forward-compatible unknown ephemeral type is silently ignored.
    sockets[0]?.emitMessage({
      seq: 0,
      ts_utc_ms: 100,
      invocation_id: 'inv_1',
      payload: { type: 'future_daemon_frame', info: 123 },
    });
    expect(errors).toEqual([]);
    expect(ephemerals).toEqual([]);
    expect(states).toEqual(['connecting', 'connected']);

    // Malformed JSON transitions to error and invokes onError without throwing uncaught.
    sockets[0]?.emitRawMessage('{not valid json');
    expect(states.at(-1)).toBe('error');
    expect(errors).toHaveLength(1);

    handle.close();
  });
});

describe('Phase 3 characterization — useConnectionStore offline grace, lagged close & cleanup', () => {
  it('ignores lagged 1013 retries for offline state, applies OFFLINE_GRACE_MS on lost sockets, and cleans timers on stop', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(100_000);
    const sockets: FakeEventSocket[] = [];
    const stream = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      reconnectBaseDelayMs: 5_000,
      reconnectMaxDelayMs: 5_000,
      laggedReconnectDelayMs: 100,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    let resolveHealth: (v: { readonly version: string }) => void = (): void => {};
    const readHealth = vi.fn(
      () => new Promise<{ readonly version: string }>((resolve) => { resolveHealth = resolve; }),
    );

    const stop = useConnectionStore.getState().watch({
      stream,
      readHealth,
      clientVersion: '1.0.0',
    });

    expect(useConnectionStore.getState().reach).toBe('connecting');
    sockets[0]?.emitOpen();
    expect(useConnectionStore.getState().reach).toBe('online');
    resolveHealth({ version: '1.0.0' });
    await vi.advanceTimersByTimeAsync(0);
    expect(selectVersionMismatch(useConnectionStore.getState())).toBe(false);

    // Lagged close (1013) MUST NOT mark the app offline, even past OFFLINE_GRACE_MS.
    sockets[0]?.emitClose(WS_CLOSE_CODE_LAGGED);
    vi.advanceTimersByTime(100);
    sockets[1]?.emitOpen();
    expect(useConnectionStore.getState().reach).toBe('online');
    expect(selectOfflineReason(useConnectionStore.getState())).toBeNull();
    expect(useConnectionStore.getState().backOnlineAtUtcMs).toBeNull();

    // Record a durable seq so next reconnect replays with ?since_seq=5.
    sockets[1]?.emitMessage(makeDurableFrame(5, 'ses_conn', { type: 'session_started' }));

    // Ordinary drop (1006): stays online during OFFLINE_GRACE_MS, flips offline at 2000ms with countdown.
    sockets[1]?.emitClose(1006);
    vi.advanceTimersByTime(OFFLINE_GRACE_MS - 1);
    expect(useConnectionStore.getState().reach).toBe('online');

    vi.advanceTimersByTime(1);
    expect(useConnectionStore.getState().reach).toBe('offline');
    expect(selectOfflineReason(useConnectionStore.getState())).not.toBeNull();
    expect(selectRetrySeconds(useConnectionStore.getState())).toBe(3);

    // Countdown ticks once per second while offline.
    vi.advanceTimersByTime(1_000);
    expect(selectRetrySeconds(useConnectionStore.getState())).toBe(2);

    // Reconnect opens with since_seq=5 -> restores online, sets backOnlineAtUtcMs & caughtUpAtUtcMs, re-reads health.
    vi.advanceTimersByTime(2_000);
    expect(sockets).toHaveLength(3);
    sockets[2]?.emitOpen();
    expect(useConnectionStore.getState().reach).toBe('online');
    expect(useConnectionStore.getState().backOnlineAtUtcMs).not.toBeNull();
    expect(useConnectionStore.getState().caughtUpAtUtcMs).toBe(useConnectionStore.getState().backOnlineAtUtcMs);
    expect(readHealth).toHaveBeenCalledTimes(2);
    resolveHealth({ version: '1.1.0' });
    await vi.advanceTimersByTimeAsync(0);
    expect(selectVersionMismatch(useConnectionStore.getState())).toBe(true);

    // Repeated stop & watch drops pending health answers from stopped generation and leaves zero active timers.
    stop();
    expect(useConnectionStore.getState().reach).toBe('connecting');
    expect(useConnectionStore.getState().daemonVersion).toBeNull();

    const stop2 = useConnectionStore.getState().watch({ stream, readHealth, clientVersion: '1.0.0' });
    sockets[3]?.emitClose(1006);
    stop2();
    // Advancing well past grace & tick intervals does not flip store back to offline after stop.
    vi.advanceTimersByTime(30_000);
    expect(useConnectionStore.getState().reach).toBe('connecting');
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('Phase 3 characterization — run, session, builder & plugin-batch WebSocket clients', () => {
  it('connectRunEvents preserves seq ordering, drops duplicates, reconnects with since_seq, and stops on terminal event or unsubscribe', () => {
    vi.useFakeTimers();
    stubGlobalWebSocket();

    const client = createFlowApiClient('http://127.0.0.1:4321');
    const received: Array<{ readonly seq: number | undefined; readonly event: RunEvent }> = [];
    const states: WebSocketConnectionState[] = [];

    const unsubscribe = client.connectRunEvents('run_char_1', {
      onEvent: (event, seq): void => { received.push({ seq, event }); },
      onStateChange: (state): void => { states.push(state); },
    });

    const ws0 = FakeGlobalWebSocket.instances[0];
    expect(ws0?.url).toBe('ws://127.0.0.1:4321/api/runs/run_char_1/ws');
    ws0?.emitOpen();

    const runFrame = (seq: number, event: RunEvent): Record<string, unknown> => ({
      seq,
      ts_utc_ms: 1_000 + seq,
      session_id: null,
      run_id: 'run_char_1',
      payload: { stream: 'run', event },
    });

    ws0?.emitMessage(
      runFrame(1, { RunStateChanged: { run_id: 'run_char_1', status: 'Running', timestamp_unix_ms: 1000, error: null } }),
    );
    // Duplicate seq 1 must be ignored.
    ws0?.emitMessage(
      runFrame(1, { RunStateChanged: { run_id: 'run_char_1', status: 'Running', timestamp_unix_ms: 1001, error: null } }),
    );
    // Non-run ('session') stream envelope on run WS is ignored cleanly without advancing seq.
    ws0?.emitMessage({
      seq: 2,
      ts_utc_ms: 1002,
      session_id: 'ses_x',
      run_id: null,
      payload: { stream: 'session', event: { type: 'session_started' } },
    });
    ws0?.emitMessage(
      runFrame(2, {
        NodeLogChunk: {
          run_id: 'run_char_1',
          node_id: 'n1',
          stream: 'Stdout',
          text: 'hello',
          timestamp_unix_ms: 1002,
        },
      }),
    );
    vi.advanceTimersByTime(16);
    expect(received.map((r) => r.seq)).toEqual([1, 2]);

    // Unexpected close 1006 triggers exponential backoff reconnect with ?since_seq=2.
    ws0?.emitClose(1006);
    vi.advanceTimersByTime(250);
    const ws1 = FakeGlobalWebSocket.instances[1];
    expect(ws1?.url).toBe('ws://127.0.0.1:4321/api/runs/run_char_1/ws?since_seq=2');
    ws1?.emitOpen();

    // Terminal event prevents further reconnects on subsequent close.
    ws1?.emitMessage(
      runFrame(3, { RunStateChanged: { run_id: 'run_char_1', status: 'Succeeded', timestamp_unix_ms: 1005, error: null } }),
    );
    ws1?.emitClose(1006);
    vi.advanceTimersByTime(10_000);
    expect(FakeGlobalWebSocket.instances).toHaveLength(2);
    expect(states.at(-1)).toBe('disconnected');

    unsubscribe();

    // Unsubscribing while a reconnect timer is pending cancels the timer cleanly.
    const unsubscribe2 = client.connectRunEvents('run_char_2', { onEvent: (): void => {} });
    const ws2 = FakeGlobalWebSocket.instances[2];
    ws2?.emitClose(1006);
    unsubscribe2();
    vi.advanceTimersByTime(10_000);
    expect(FakeGlobalWebSocket.instances).toHaveLength(3);
    expect(vi.getTimerCount()).toBe(0);
  });

  it('connectSessionEvents preserves seq order, drops duplicates, reconnects with since_seq, and cancels timers on unsubscribe', () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const client = createSpec003ApiClient('http://127.0.0.1:4321', {
      webSocketFactory: (url: string): BuilderWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });

    const frames: SessionEventFrame[] = [];
    const states: WebSocketConnectionState[] = [];
    const stop = client.connectSessionEvents?.('ses_char_ws', {
      onEvent: (frame): void => { frames.push(frame); },
      onStateChange: (state): void => { states.push(state); },
    });
    expect(stop).toBeDefined();

    expect(sockets[0]?.url).toBe('ws://127.0.0.1:4321/api/sessions/ses_char_ws/ws');
    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurableFrame(1, 'ses_char_ws', { type: 'session_started' }));
    sockets[0]?.emitMessage(makeDurableFrame(1, 'ses_char_ws', { type: 'session_started' }));
    sockets[0]?.emitMessage(makeDurableFrame(2, 'ses_char_ws', { type: 'turn_started', turn_id: 'trn_1' }, 'trn_1'));
    expect(frames.map((f) => [f.seq, f.type])).toEqual([[1, 'session_started'], [2, 'turn_started']]);

    sockets[0]?.emitClose(1006);
    vi.advanceTimersByTime(250);
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/api/sessions/ses_char_ws/ws?since_seq=2');

    // Unsubscribe while connecting/reconnecting closes socket and cancels pending timers.
    sockets[1]?.emitClose(1006);
    stop?.();
    vi.advanceTimersByTime(10_000);
    expect(sockets).toHaveLength(2);
    expect(states.at(-1)).toBe('disconnected');
    expect(vi.getTimerCount()).toBe(0);
  });

  it('subscribeChatStream and subscribeRunBatch preserve order, survive malformed frames safely, and ignore post-unsubscribe frames', () => {
    stubGlobalWebSocket();

    // Builder stream
    const builderSockets: FakeEventSocket[] = [];
    const builderFrames: BuilderStreamFrame[] = [];
    const builderErrors: Error[] = [];
    const builderStates: WebSocketConnectionState[] = [];
    const stopBuilder = subscribeChatStream(
      'bchat_char_1',
      (frame): void => { builderFrames.push(frame); },
      {
        baseUrl: 'http://127.0.0.1:4321',
        projectId: 'proj_1',
        webSocketFactory: (url): BuilderWebSocketLike => {
          const socket = new FakeEventSocket(url);
          builderSockets.push(socket);
          return socket;
        },
        onStateChange: (s): void => { builderStates.push(s); },
        onError: (e): void => { builderErrors.push(e); },
      },
    );

    const bSock = builderSockets[0];
    expect(bSock?.url).toBe('ws://127.0.0.1:4321/api/builder/chats/bchat_char_1/ws?project_id=proj_1');
    bSock?.emitOpen();
    bSock?.emitMessage({ type: 'text_delta', delta: 'A' });
    bSock?.emitMessage({ type: 'text_delta', delta: 'B' });
    bSock?.emitRawMessage('not-json');
    expect(builderFrames).toEqual([
      { type: 'text_delta', delta: 'A' },
      { type: 'text_delta', delta: 'B' },
    ]);
    expect(builderErrors).toHaveLength(1);
    expect(builderStates).toEqual(['connecting', 'connected', 'error']);

    stopBuilder();
    // Late frames after unsubscribe must not be delivered.
    bSock?.emitMessage({ type: 'text_delta', delta: 'C' });
    expect(builderFrames).toHaveLength(2);
    expect(bSock?.closeCalls).toHaveLength(1);

    // Plugin run batch stream
    const pluginClient = createPluginHostApiClient('http://127.0.0.1:4321');
    const batchEvents: PluginRunBatchEvent[] = [];
    const stopBatch = pluginClient.subscribeRunBatch('knowledge', 'batch_1', 'proj_1', (event): void => {
      batchEvents.push(event);
    });

    const pSock = FakeGlobalWebSocket.instances[0];
    expect(pSock?.url).toBe('ws://127.0.0.1:4321/api/plugins/knowledge/run-batches/batch_1/ws?project_id=proj_1');
    pSock?.emitOpen();
    pSock?.emitRawMessage('{corrupt');
    pSock?.emitMessage({ kind: 'data_changed', plugin_id: 'knowledge' });
    pSock?.emitMessage({ kind: 'data_changed', plugin_id: 'knowledge' });
    expect(batchEvents).toEqual([
      { kind: 'data_changed', plugin_id: 'knowledge' },
      { kind: 'data_changed', plugin_id: 'knowledge' },
    ]);

    stopBatch();
    pSock?.emitMessage({ kind: 'data_changed', plugin_id: 'knowledge' });
    expect(batchEvents).toHaveLength(2);
    expect(pSock?.closeCalls).toHaveLength(1);
  });
});

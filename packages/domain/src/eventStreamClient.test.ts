import { afterEach, describe, expect, it, vi } from 'vitest';
import type { EphemeralEvent, EphemeralPayload, SessionId, TurnId } from '@prometheon/contracts';
import {
  WS_CLOSE_CODE_LAGGED,
  createEventStreamClient,
  type DurableEventFrame,
  type EventWebSocketLike,
} from './eventStreamClient';
import { useAttentionStore } from './attentionStore';
import { useSessionStore } from './sessionStore';
import { createSpec003ApiClient } from './spec003ApiClient';
import { makeSession, makeTurn } from './testing';

class FakeWebSocket implements EventWebSocketLike {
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
    const group = this.listeners.get(type) ?? new Set<(event: unknown) => void>();
    group.add(listener);
    this.listeners.set(type, group);
  }

  emitOpen(): void {
    this.readyState = 1;
    this.dispatch('open', {});
  }

  emitMessage(frame: unknown): void {
    this.dispatch('message', { data: JSON.stringify(frame) });
  }

  emitClose(code?: number, reason?: string): void {
    this.readyState = 3;
    this.dispatch('close', { ...(code !== undefined ? { code } : {}), ...(reason !== undefined ? { reason } : {}) });
  }

  private dispatch(type: string, event: unknown): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) listener(event);
  }
}

function makeDurable(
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

function makeEphemeral(invocationId: string, payload: EphemeralPayload, sessionId?: SessionId): Record<string, unknown> {
  return {
    seq: 0,
    ts_utc_ms: 1_700_000_000_500,
    invocation_id: invocationId,
    ...(sessionId !== undefined ? { session_id: sessionId } : {}),
    payload,
  };
}

function createHarness(): {
  readonly sockets: FakeWebSocket[];
  readonly client: ReturnType<typeof createEventStreamClient>;
} {
  const sockets: FakeWebSocket[] = [];
  const client = createEventStreamClient({
    baseUrl: 'http://127.0.0.1:4321',
    reconnectBaseDelayMs: 50,
    reconnectMaxDelayMs: 200,
    laggedReconnectDelayMs: 10,
    webSocketFactory: (url: string): EventWebSocketLike => {
      const socket = new FakeWebSocket(url);
      sockets.push(socket);
      return socket;
    },
  });
  return { sockets, client };
}

afterEach(() => {
  useSessionStore.getState().reset();
  vi.useRealTimers();
});

describe('createEventStreamClient', () => {
  it('shares one WebSocket per open session and closes it when the last subscriber leaves', () => {
    const { sockets, client } = createHarness();
    const seenA: number[] = [];
    const seenB: number[] = [];
    const handleA = client.openSessionStream('ses_shared', { onEvent: (f) => seenA.push(f.seq) });
    const handleB = client.openSessionStream('ses_shared', { onEvent: (f) => seenB.push(f.seq) });

    expect(sockets).toHaveLength(1);
    expect(sockets[0]?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_shared');
    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurable(1, 'ses_shared', { type: 'round_started', round: 1 }));
    expect(seenA).toEqual([1]);
    expect(seenB).toEqual([1]);

    handleA.close();
    expect(sockets[0]?.closeCalls).toHaveLength(0);
    handleB.close();
    expect(sockets[0]?.closeCalls).toHaveLength(1);

    const handleC = client.openSessionStream('ses_shared', {});
    expect(sockets).toHaveLength(2);
    handleC.close();
  });

  it('replays from ?since_seq=lastSeq on drop, drops duplicate seqs, and passes seq=0 ephemeral frames', () => {
    vi.useFakeTimers();
    const { sockets, client } = createHarness();
    const durables: DurableEventFrame[] = [];
    const ephemerals: EphemeralEvent[] = [];
    const handle = client.openSessionStream('ses_replay', {
      onEvent: (frame) => durables.push(frame),
      onEphemeral: (event) => ephemerals.push(event),
    });

    const first = sockets[0];
    expect(first?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_replay');
    first?.emitOpen();
    first?.emitMessage(makeDurable(1, 'ses_replay', { type: 'round_started', round: 1 }));
    first?.emitMessage(makeEphemeral('inv_1', { type: 'text_delta', text: 'hel' }, 'ses_replay'));
    first?.emitMessage(makeDurable(2, 'ses_replay', { type: 'turn_started', turn_id: 'trn_1', step_id: 's1', round: 1 }, 'trn_1'));
    first?.emitMessage(makeEphemeral('inv_1', { type: 'reasoning_delta', text: 'think' }, 'ses_replay'));
    first?.emitMessage(makeEphemeral('inv_1', { type: 'log', stream: 'Stderr', line: 'warn' }, 'ses_replay'));
    first?.emitMessage(makeEphemeral('inv_1', { type: 'progress', last_action: 'edit', elapsed_ms: 400 }, 'ses_replay'));
    first?.emitMessage(makeEphemeral('inv_1', { type: 'inside_changed', active_subagents: 2 }, 'ses_replay'));
    first?.emitMessage(makeDurable(2, 'ses_replay', { type: 'turn_started', turn_id: 'trn_1', step_id: 's1', round: 1 }, 'trn_1'));
    expect(handle.getLastSeq()).toBe(2);
    expect(durables.map((d) => d.seq)).toEqual([1, 2]);
    expect(ephemerals.map((e) => e.payload.type)).toEqual([
      'text_delta', 'reasoning_delta', 'log', 'progress', 'inside_changed',
    ]);

    first?.emitClose(1006);
    vi.advanceTimersByTime(50);
    const second = sockets[1];
    expect(second?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_replay?since_seq=2');
    second?.emitOpen();
    second?.emitMessage(makeDurable(1, 'ses_replay', { type: 'round_started', round: 1 }));
    second?.emitMessage(makeDurable(2, 'ses_replay', { type: 'turn_started', turn_id: 'trn_1', step_id: 's1', round: 1 }, 'trn_1'));
    second?.emitMessage(makeEphemeral('inv_1', { type: 'text_delta', text: 'lo' }, 'ses_replay'));
    second?.emitMessage(makeDurable(3, 'ses_replay', { type: 'turn_finished', turn_id: 'trn_1', status: 'Done' }, 'trn_1'));

    expect(durables.map((d) => d.seq)).toEqual([1, 2, 3]);
    expect(ephemerals).toHaveLength(6);
    expect(client.getSessionLastSeq('ses_replay')).toBe(3);
    handle.close();
  });

  it('recovers from close code 1013 lag cutoff with onLagged snapshot callback and ?tail=true live resumption', () => {
    vi.useFakeTimers();
    const { sockets, client } = createHarness();
    const seqs: number[] = [];
    const laggedAt: number[] = [];
    const handle = client.openSessionStream('ses_lag', {
      onEvent: (f) => seqs.push(f.seq),
      onLagged: (seq) => laggedAt.push(seq),
    });

    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurable(4, 'ses_lag', { type: 'round_started', round: 1 }));
    sockets[0]?.emitClose(WS_CLOSE_CODE_LAGGED, 'lagged');
    expect(laggedAt).toEqual([4]);

    vi.advanceTimersByTime(10);
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/ws/sessions/ses_lag?tail=true');
    sockets[1]?.emitOpen();
    sockets[1]?.emitMessage(makeDurable(10_010, 'ses_lag', { type: 'session_paused', reason: { reason: 'user' } }));
    sockets[1]?.emitMessage(makeDurable(10_010, 'ses_lag', { type: 'session_paused', reason: { reason: 'user' } }));
    expect(seqs).toEqual([4, 10_010]);
    handle.close();
  });

  it('keeps trying at its longest delay once its attempts are spent, and tells a listener that joins after the replay that it is over', () => {
    vi.useFakeTimers();
    const sockets: FakeWebSocket[] = [];
    const client = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321', reconnectBaseDelayMs: 50, reconnectMaxDelayMs: 200, maxReconnectAttempts: 1,
      webSocketFactory: (url: string): EventWebSocketLike => { const s = new FakeWebSocket(url); sockets.push(s); return s; },
    });
    const states: string[] = [];
    const first = client.openSessionStream('ses_away', { onStateChange: (s) => states.push(s) });
    sockets[0]?.emitClose(1006);
    vi.advanceTimersByTime(50);
    sockets[1]?.emitClose(1006);
    expect(states.at(-1)).toBe('error');
    vi.advanceTimersByTime(199);
    expect(sockets).toHaveLength(2);
    vi.advanceTimersByTime(1);
    sockets[2]?.emitClose(1006);
    vi.advanceTimersByTime(200);
    sockets[3]?.emitOpen();
    expect(states.at(-1)).toBe('connected');

    const done = makeEphemeral('', { type: 'replay_done' }, 'ses_away');
    sockets[3]?.emitMessage(done);
    const late: string[] = [];
    const second = client.openSessionStream('ses_away', { onEphemeral: (e) => late.push(e.payload.type) });
    expect(late).toEqual(['replay_done']);
    // A new socket replays again: a listener that joins before its end is not told yet.
    sockets[3]?.emitClose(1006);
    vi.advanceTimersByTime(50);
    sockets[4]?.emitOpen();
    const third: string[] = [];
    const handle = client.openSessionStream('ses_away', { onEphemeral: (e) => third.push(e.payload.type) });
    expect(third).toEqual([]);
    sockets[4]?.emitMessage(done);
    expect([late, third]).toEqual([['replay_done', 'replay_done'], ['replay_done']]);
    for (const h of [first, second, handle]) h.close();
  });

  it('delivers /ws/global events across multiple workspaces whose local seq counters differ', () => {
    const { sockets, client } = createHarness();
    const seen: Array<{ readonly sessionId: string | null; readonly seq: number }> = [];
    const stop = client.subscribeGlobal({
      onEvent: (f) => seen.push({ sessionId: f.session_id, seq: f.seq }),
    });

    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurable(50, 'ses_workspace_a', { type: 'round_started', round: 1 }));
    sockets[0]?.emitMessage(makeDurable(1, 'ses_workspace_b', { type: 'round_started', round: 1 }));
    sockets[0]?.emitMessage(makeDurable(1, 'ses_workspace_b', { type: 'round_started', round: 1 }));
    sockets[0]?.emitMessage(makeDurable(51, 'ses_workspace_a', { type: 'session_paused', reason: { reason: 'user' } }));
    expect(seen).toEqual([
      { sessionId: 'ses_workspace_a', seq: 50 },
      { sessionId: 'ses_workspace_b', seq: 1 },
      { sessionId: 'ses_workspace_a', seq: 51 },
    ]);
    stop();
  });

  it('frames follow/unfollow commands and re-sends active follows after reconnect', () => {
    vi.useFakeTimers();
    const { sockets, client } = createHarness();
    useSessionStore.getState().setEventStreamClient(client);
    const handle = client.openSessionStream('ses_follow', {});

    handle.follow('inv_a');
    expect(sockets[0]?.sent).toEqual([]);
    sockets[0]?.emitOpen();
    expect(sockets[0]?.sent).toEqual(['{"follow":"inv_a"}']);

    client.follow('ses_follow', 'inv_b');
    const stopStoreFollow = useSessionStore.getState().followInvocation('ses_follow', 'inv_c');
    expect(sockets[0]?.sent).toEqual(['{"follow":"inv_a"}', '{"follow":"inv_b"}', '{"follow":"inv_c"}']);

    handle.unfollow('inv_a');
    expect(sockets[0]?.sent.at(-1)).toBe('{"unfollow":"inv_a"}');

    sockets[0]?.emitClose(WS_CLOSE_CODE_LAGGED);
    vi.advanceTimersByTime(10);
    sockets[1]?.emitOpen();
    expect(sockets[1]?.sent).toEqual(['{"follow":"inv_b"}', '{"follow":"inv_c"}']);

    stopStoreFollow();
    expect(sockets[1]?.sent.at(-1)).toBe('{"unfollow":"inv_c"}');
    client.unfollow('ses_follow', 'inv_b');
    expect(sockets[1]?.sent.at(-1)).toBe('{"unfollow":"inv_b"}');
    handle.close();
  });

  it('updates useSessionStore from /ws/global and streams standalone /ws/invocations/{id}', async () => {
    vi.useFakeTimers();
    const { sockets, client } = createHarness();
    const base = makeSession({
      id: 'ses_global',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_g1', session_id: 'ses_global', status: 'Pending' })],
    });
    const refreshed = makeSession({ ...base, status: 'Completed', turns: [makeTurn({ id: 'trn_g1', session_id: 'ses_global', status: 'Done' })] });
    const listSessions = vi.fn(() => Promise.resolve([refreshed]));
    const listAttention = vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] }));
    useSessionStore.getState().setSessions([base]);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4321'), listSessions, listAttention });
    useSessionStore.getState().setEventStreamClient(client);

    const stopA = useSessionStore.getState().watchGlobalSessions();
    const stopB = useSessionStore.getState().watchGlobalSessions();
    // One socket for the sessions and what waits for the person; the list is read when it opens.
    expect(sockets).toHaveLength(1);
    expect(sockets[0]?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1');
    expect(listAttention).not.toHaveBeenCalled();
    sockets[0]?.emitOpen();
    expect(listAttention).toHaveBeenCalledTimes(1);

    sockets[0]?.emitMessage(makeDurable(1, 'ses_global', { type: 'turn_started', turn_id: 'trn_g1', step_id: 's1', round: 1 }, 'trn_g1'));
    expect(useSessionStore.getState().sessions[0]?.turns[0]?.status).toBe('Running');

    sockets[0]?.emitMessage(makeDurable(2, 'ses_global', { type: 'turn_finished', turn_id: 'trn_g1', status: 'Done' }, 'trn_g1'));
    expect(useSessionStore.getState().sessions[0]?.turns[0]?.status).toBe('Done');

    sockets[0]?.emitMessage(makeDurable(3, 'ses_global', { type: 'session_finished', status: 'Completed' }));
    expect(useSessionStore.getState().sessions[0]?.status).toBe('Completed');

    // The list is read again quietly: the pages' loading and error line stay as they are.
    useSessionStore.setState({ errorMessage: 'kept' });
    vi.advanceTimersByTime(20);
    await Promise.resolve();
    expect(listSessions).toHaveBeenCalledTimes(1);
    expect([useSessionStore.getState().loading, useSessionStore.getState().errorMessage]).toEqual([false, 'kept']);
    useSessionStore.setState({ errorMessage: null });

    sockets[0]?.emitClose(1006);
    vi.advanceTimersByTime(50);
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1&since_seq=3');
    sockets[1]?.emitOpen();
    expect(listAttention).toHaveBeenCalledTimes(2);
    stopA();
    expect(sockets[1]?.closeCalls).toHaveLength(0);
    stopB();
    expect(sockets[1]?.closeCalls).toHaveLength(1);

    const invEphemerals: EphemeralEvent[] = [];
    const stopInv = client.subscribeInvocation('inv_trial_1', { onEphemeral: (e) => invEphemerals.push(e) });
    const invSocket = sockets[2];
    expect(invSocket?.url).toBe('ws://127.0.0.1:4321/ws/invocations/inv_trial_1');
    invSocket?.emitOpen();
    invSocket?.emitMessage(makeEphemeral('inv_trial_1', { type: 'text_delta', text: 'trial output' }));
    expect(invEphemerals).toHaveLength(1);
    invSocket?.emitClose(1000);
    vi.advanceTimersByTime(500);
    expect(sockets).toHaveLength(3);
    stopInv();
  });
});

describe('attention frames of /ws/global (ATTENTION-03)', () => {
  it('reach the attention store on the shared socket, never move a cursor, and the open gates follow them', async () => {
    vi.useFakeTimers();
    const { sockets, client } = createHarness();
    const gate = { gate_id: 'gat_1', session_id: 'ses_a', kind: 'approve_output', version: 1, prompt: 'Approve', opened_at_utc_ms: 1 };
    const item = { id: 'att_gate_gat_1', kind: 'HumanReviewGate', session_id: 'ses_a', session_title: 'Calc', project_name: 'P', sentence: 'Approve', action_label: 'Approve', waiting_since_utc_ms: 1, gate };
    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4321'), listSessions: vi.fn(() => Promise.resolve([])), listAttention: vi.fn(() => new Promise<never>(() => {})),
    });
    useSessionStore.getState().setEventStreamClient(client);
    const stop = useSessionStore.getState().watchGlobalSessions();
    sockets[0]?.emitOpen();
    sockets[0]?.emitMessage(makeDurable(4, 'ses_a', { type: 'round_started', round: 1 }));
    sockets[0]?.emitMessage({ seq: 0, ts_utc_ms: 9, attention: { items: [item], notices: [], activity: [] } });
    expect(useAttentionStore.getState().items.map((i) => i.id)).toEqual(['att_gate_gat_1']);
    expect(useSessionStore.getState().gates?.map((g) => g.gate_id)).toEqual(['gat_1']);
    expect(client.getGlobalLastSeq()).toBe(4);
    sockets[0]?.emitClose(1006);
    vi.advanceTimersByTime(50);
    expect(sockets[1]?.url).toBe('ws://127.0.0.1:4321/ws/global?attention=1&since_seq=4');
    stop();
    expect(useAttentionStore.getState().loaded).toBe(false);
  });
});

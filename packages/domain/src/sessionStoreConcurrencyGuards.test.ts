import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AvailableRoutesResponse,
  HeldBreakpoint,
  Session,
  SessionId,
} from '@prometheon/contracts';
import {
  WS_CLOSE_CODE_LAGGED,
  createEventStreamClient,
} from './eventStreamClient';
import type { EventWebSocketLike } from './eventStreamClient';
import { useNavigationStore } from './navigationStore';
import { ownerRoutesKey, useSessionStore } from './sessionStore';
import { Spec002ApiError } from './spec002ApiClient';
import { createSpec003ApiClient } from './spec003ApiClient';
import type { SessionEventHandlers, Spec003ApiClient } from './spec003ApiClient';
import { makeSession, makeTurn } from './testing/sessionFixtures';

class FakeEventSocket implements EventWebSocketLike {
  readonly url: string;
  readyState = 0;
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();

  constructor(url: string) {
    this.url = url;
  }

  send(_data: string): void {}

  close(): void {
    this.readyState = 3;
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }

  open(): void {
    this.readyState = 1;
    for (const listener of [...(this.listeners.get('open') ?? [])]) listener({});
  }

  emit(frame: unknown): void {
    const payload = { data: JSON.stringify(frame) };
    for (const listener of [...(this.listeners.get('message') ?? [])]) {
      listener(payload);
    }
  }

  drop(code: number): void {
    this.readyState = 3;
    for (const listener of [...(this.listeners.get('close') ?? [])]) {
      listener({ code });
    }
  }
}

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (err: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = (): void => {};
  let reject: (err: unknown) => void = (): void => {};
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeClient(overrides: Partial<Spec003ApiClient> = {}): Spec003ApiClient {
  return {
    ...createSpec003ApiClient('http://127.0.0.1:4321'),
    ...overrides,
  };
}

function makeHeldBreakpoint(
  sessionId: SessionId,
  breakpointId: string,
  nodeId: string,
): HeldBreakpoint {
  return {
    breakpoint_id: breakpointId,
    run_id: `run_${breakpointId}`,
    held: {
      session_id: sessionId,
      target: { target: 'node', node_id: nodeId },
      node_id: nodeId,
      brief: `Brief for ${breakpointId}`,
      named_values: {},
      resolved_prompt: `Prompt for ${breakpointId}`,
      expected_output_kind: 'Text',
      can_manual_replace: true,
      held_at_utc_ms: 1_700_000_000_000,
    },
  };
}

function makeRoutesResponse(
  sessionId: SessionId,
  folderId: string | null,
  agentName: string,
  ownersChecked: boolean,
): AvailableRoutesResponse {
  return {
    session_id: sessionId,
    folder_id: folderId,
    routes: [{ node_id: `node_${agentName}`, agent_name: agentName }],
    owners_checked: ownersChecked,
  };
}

beforeEach(() => {
  useSessionStore.getState().reset();
});

afterEach(() => {
  useSessionStore.getState().reset();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('P8-SESSION-CONCURRENCY: monotonic request-sequence guards', () => {
  it('loadSessions drops stale reversed-order responses, stale rejections, and pre-reset responses', async () => {
    const req1 = deferred<Session[]>();
    const req2 = deferred<Session[]>();
    const req3 = deferred<Session[]>();
    const req4 = deferred<Session[]>();
    const req5 = deferred<Session[]>();
    const queue = [req1, req2, req3, req4, req5];
    let idx = 0;

    const client = makeClient({
      listSessions: vi.fn((): Promise<Session[]> => {
        const next = queue[idx];
        idx += 1;
        return next !== undefined ? next.promise : Promise.resolve([]);
      }),
    });

    // Overlapping reads: #2 settles first, #1 settles late and MUST NOT overwrite #2.
    const p1 = useSessionStore.getState().loadSessions(client);
    const p2 = useSessionStore.getState().loadSessions(client);
    req2.resolve([makeSession({ id: 'ses_new', title: 'Newer List', status: 'Running' })]);
    await p2;
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_new']);
    expect(useSessionStore.getState().loading).toBe(false);
    expect(useSessionStore.getState().errorMessage).toBeNull();

    req1.resolve([makeSession({ id: 'ses_stale', title: 'Stale List', status: 'Paused' })]);
    await p1;
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_new']);
    expect(useSessionStore.getState().runningSessionsKey).toBe('ses_new');

    // Stale read #3 fails while #4 is still in flight -> must not clear loading or record stale error.
    const p3 = useSessionStore.getState().loadSessions(client);
    const p4 = useSessionStore.getState().loadSessions(client);
    req3.reject(new Error('stale timeout'));
    await p3;
    expect(useSessionStore.getState().loading).toBe(true);
    expect(useSessionStore.getState().errorMessage).toBeNull();

    req4.resolve([makeSession({ id: 'ses_4', title: 'Fourth List' })]);
    await p4;
    expect(useSessionStore.getState().loading).toBe(false);
    expect(useSessionStore.getState().errorMessage).toBeNull();
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_4']);

    // Pre-reset in-flight read settling after reset() is discarded.
    const p5 = useSessionStore.getState().loadSessions(client);
    useSessionStore.getState().reset();
    req5.resolve([makeSession({ id: 'ses_ghost', title: 'Pre-reset ghost' })]);
    await p5;
    expect(useSessionStore.getState().sessions).toEqual([]);
  });

  it('loadHeldBreakpoints drops reversed-order stale responses per session and isolates distinct sessions', async () => {
    const bp1 = deferred<HeldBreakpoint[]>();
    const bp2 = deferred<HeldBreakpoint[]>();
    const bpOther = deferred<HeldBreakpoint[]>();
    const bpPreReset = deferred<HeldBreakpoint[]>();

    let sameSessionCalls = 0;
    const client = makeClient({
      listHeldBreakpoints: vi.fn((sessionId: SessionId): Promise<HeldBreakpoint[]> => {
        if (sessionId === 'ses_bp_b') return bpOther.promise;
        if (sessionId === 'ses_bp_reset') return bpPreReset.promise;
        sameSessionCalls += 1;
        return sameSessionCalls === 1 ? bp1.promise : bp2.promise;
      }),
    });

    const p1 = useSessionStore.getState().loadHeldBreakpoints('ses_bp_a', client);
    const p2 = useSessionStore.getState().loadHeldBreakpoints('ses_bp_a', client);
    const pOther = useSessionStore.getState().loadHeldBreakpoints('ses_bp_b', client);

    bp2.resolve([makeHeldBreakpoint('ses_bp_a', 'bp_new', 'node_new')]);
    await p2;
    expect(useSessionStore.getState().heldBreakpoints['ses_bp_a']?.map((b) => b.breakpoint_id)).toEqual(['bp_new']);

    // Stale #1 resolves late and MUST NOT overwrite #2.
    bp1.resolve([makeHeldBreakpoint('ses_bp_a', 'bp_stale', 'node_stale')]);
    await p1;
    expect(useSessionStore.getState().heldBreakpoints['ses_bp_a']?.map((b) => b.breakpoint_id)).toEqual(['bp_new']);

    // Distinct session read is NOT cancelled by ses_bp_a's reads.
    bpOther.resolve([makeHeldBreakpoint('ses_bp_b', 'bp_other', 'node_other')]);
    await pOther;
    expect(useSessionStore.getState().heldBreakpoints['ses_bp_b']?.map((b) => b.breakpoint_id)).toEqual(['bp_other']);

    // Pre-reset in-flight read settling after reset() is dropped.
    const pReset = useSessionStore.getState().loadHeldBreakpoints('ses_bp_reset', client);
    useSessionStore.getState().reset();
    bpPreReset.resolve([makeHeldBreakpoint('ses_bp_reset', 'bp_ghost', 'node_ghost')]);
    await pReset;
    expect(useSessionStore.getState().heldBreakpoints).toEqual({});
  });

  it('loadOwnerRoutes drops stale responses per (sessionId, folderId) while allowing parallel folders on one session', async () => {
    const f1Old = deferred<AvailableRoutesResponse>();
    const f1New = deferred<AvailableRoutesResponse>();
    const f1StaleFail = deferred<AvailableRoutesResponse>();
    const f1Latest = deferred<AvailableRoutesResponse>();
    const f2Parallel = deferred<AvailableRoutesResponse>();
    const fReset = deferred<AvailableRoutesResponse>();

    let f1Call = 0;
    const client = makeClient({
      getSessionRoutes: vi.fn((sessionId: SessionId, folderId: string | null): Promise<AvailableRoutesResponse> => {
        if (sessionId === 'ses_reset') return fReset.promise;
        if (folderId === 'fld_2') return f2Parallel.promise;
        f1Call += 1;
        if (f1Call === 1) return f1Old.promise;
        if (f1Call === 2) return f1New.promise;
        if (f1Call === 3) return f1StaleFail.promise;
        return f1Latest.promise;
      }),
    });

    // Overlapping reads for ('ses_rt', 'fld_1') + concurrent read for ('ses_rt', 'fld_2').
    const pOld = useSessionStore.getState().loadOwnerRoutes('ses_rt', 'fld_1', client);
    const pNew = useSessionStore.getState().loadOwnerRoutes('ses_rt', 'fld_1', client);
    const pOtherFolder = useSessionStore.getState().loadOwnerRoutes('ses_rt', 'fld_2', client);

    f1New.resolve(makeRoutesResponse('ses_rt', 'fld_1', 'NewOwner', true));
    await pNew;
    expect(useSessionStore.getState().ownerRoutes[ownerRoutesKey('ses_rt', 'fld_1')]?.map((r) => r.agent_name)).toEqual(['NewOwner']);

    // Stale f1Old resolves late: must NOT overwrite fld_1 routes or ownersChecked.
    f1Old.resolve(makeRoutesResponse('ses_rt', 'fld_1', 'StaleOwner', false));
    await pOld;
    expect(useSessionStore.getState().ownerRoutes[ownerRoutesKey('ses_rt', 'fld_1')]?.map((r) => r.agent_name)).toEqual(['NewOwner']);

    // Parallel fld_2 still commits cleanly without colliding with fld_1.
    f2Parallel.resolve(makeRoutesResponse('ses_rt', 'fld_2', 'Folder2Owner', true));
    await pOtherFolder;
    expect(useSessionStore.getState().ownerRoutes[ownerRoutesKey('ses_rt', 'fld_2')]?.map((r) => r.agent_name)).toEqual(['Folder2Owner']);
    expect(useSessionStore.getState().ownersChecked['ses_rt']).toBe(true);

    // Stale rejection for ('ses_rt', 'fld_1') after a newer read succeeds must NOT clear routes to [].
    const pStaleFail = useSessionStore.getState().loadOwnerRoutes('ses_rt', 'fld_1', client);
    const pLatest = useSessionStore.getState().loadOwnerRoutes('ses_rt', 'fld_1', client);
    f1Latest.resolve(makeRoutesResponse('ses_rt', 'fld_1', 'LatestOwner', true));
    await pLatest;
    f1StaleFail.reject(new Error('stale network failure'));
    await pStaleFail;
    expect(useSessionStore.getState().ownerRoutes[ownerRoutesKey('ses_rt', 'fld_1')]?.map((r) => r.agent_name)).toEqual(['LatestOwner']);

    // Pre-reset in-flight read settling after reset() is dropped.
    const pReset = useSessionStore.getState().loadOwnerRoutes('ses_reset', 'fld_1', client);
    useSessionStore.getState().reset();
    fReset.resolve(makeRoutesResponse('ses_reset', 'fld_1', 'GhostOwner', true));
    await pReset;
    expect(useSessionStore.getState().ownerRoutes).toEqual({});
    expect(useSessionStore.getState().ownersChecked).toEqual({});
  });
});

describe('P8-SESSION-CONCURRENCY: watchSession & watchGlobalSessions unwatch frame cancellation', () => {
  it('watchSession cancels queued refresh and card-move frames on final unwatch with 0 post-teardown fetches', async () => {
    vi.useFakeTimers();
    const handlersBySession = new Map<SessionId, SessionEventHandlers>();
    const ses = makeSession({
      id: 'ses_watch',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_1', session_id: 'ses_watch', status: 'Pending' })],
    });
    useSessionStore.getState().setSessions([ses]);

    const getSession = vi.fn(() => Promise.resolve({ ...ses, title: 'Refreshed' }));
    const stopSpy = vi.fn();
    const client = makeClient({
      getSession,
      connectSessionEvents: (sessionId, handlers): (() => void) => {
        handlersBySession.set(sessionId, handlers);
        return (): void => {
          stopSpy();
          handlersBySession.delete(sessionId);
        };
      },
    });
    useSessionStore.getState().setClient(client);

    // Shared ref-counted watch: releasing the first watcher keeps frames active; releasing the last cancels them.
    const unwatch1 = useSessionStore.getState().watchSession('ses_watch');
    const unwatch2 = useSessionStore.getState().watchSession('ses_watch');

    const handlers = handlersBySession.get('ses_watch');
    handlers?.onEvent({
      seq: 1,
      stream: 'session',
      type: 'card_moved',
      cardMoved: { cardId: 'crd_1', from: 'Backlog', to: 'InProgress', reason: null, comment: null, atUtcMs: 10 },
    });
    handlers?.onEvent({ seq: 2, stream: 'session', type: 'turn_started' });

    // Unwatch both BEFORE the scheduled frame executes.
    unwatch1();
    expect(stopSpy).not.toHaveBeenCalled();
    unwatch2();
    expect(stopSpy).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(100);
    expect(getSession).not.toHaveBeenCalled();
    expect(useSessionStore.getState().cardMoves['ses_watch']).toBeUndefined();
  });

  it('watchGlobalSessions cancels scheduled frame reloads on unwatch (both rAF and setTimeout fallback)', async () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const ses = makeSession({ id: 'ses_g', status: 'Running' });
    useSessionStore.getState().setSessions([ses]);

    const listSessions = vi.fn(() => Promise.resolve([ses]));
    const listAttention = vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] }));
    const client = makeClient({ listSessions, listAttention });
    const streamClient = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      laggedReconnectDelayMs: 10,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeEventSocket(url);
        sockets.push(socket);
        return socket;
      },
    });
    useSessionStore.getState().setClient(client);
    useSessionStore.getState().setEventStreamClient(streamClient);

    // 1. Default rAF path: schedule refresh via event + lag, then unwatch before frame fires.
    const unwatch1 = useSessionStore.getState().watchGlobalSessions();
    sockets[0]?.open();
    sockets[0]?.emit({
      seq: 1,
      ts_utc_ms: 100,
      session_id: 'ses_g',
      payload: { stream: 'session', event: { type: 'session_paused' } },
    });
    sockets[0]?.drop(WS_CLOSE_CODE_LAGGED);
    unwatch1();

    await vi.advanceTimersByTimeAsync(100);
    expect(listSessions).not.toHaveBeenCalled();

    // 2. Fallback setTimeout(16) path when requestAnimationFrame is unavailable.
    const originalRaf = globalThis.requestAnimationFrame;
    vi.stubGlobal('requestAnimationFrame', undefined);
    try {
      const unwatch2 = useSessionStore.getState().watchGlobalSessions();
      const sock = sockets.at(-1);
      sock?.open();
      sock?.emit({
        seq: 2,
        ts_utc_ms: 200,
        session_id: 'ses_g',
        payload: { stream: 'session', event: { type: 'session_resumed' } },
      });
      unwatch2();

      await vi.advanceTimersByTimeAsync(100);
      expect(listSessions).not.toHaveBeenCalled();
    } finally {
      vi.stubGlobal('requestAnimationFrame', originalRaf);
    }
  });
});

describe('the session list after a watch ends, a gone session and a failed list load (W7-LIVE2)', () => {
  const streamOf = (sockets: FakeEventSocket[]): ReturnType<typeof createEventStreamClient> => createEventStreamClient({
    baseUrl: 'http://127.0.0.1:4321',
    webSocketFactory: (url): EventWebSocketLike => {
      const socket = new FakeEventSocket(url);
      sockets.push(socket);
      return socket;
    },
  });
  afterEach(() => { useNavigationStore.getState().resetNavigation(); });

  it('lets a session kept only while followed go once its watch ends, and closes a followed session whose read answers 404', async () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const handlers = new Map<SessionId, SessionEventHandlers>();
    const ses = makeSession({ id: 'ses_w', status: 'Running' });
    const getSession = vi.fn(() => Promise.reject(new Spec002ApiError(404, 'Session not found')));
    const listSessions = vi.fn(() => Promise.resolve([]));
    useSessionStore.getState().setSessions([ses]);
    useSessionStore.getState().setClient(makeClient({
      listSessions, getSession, listAttention: vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] })),
      connectSessionEvents: (sessionId, h): (() => void) => { handlers.set(sessionId, h); return (): void => { handlers.delete(sessionId); }; },
    }));
    useSessionStore.getState().setEventStreamClient(streamOf(sockets));
    const stopGlobal = useSessionStore.getState().watchGlobalSessions();
    sockets[0]?.open();

    // Followed, it stays although the list leaves it out; its watch ended, the list is read again and it goes.
    const unwatch = useSessionStore.getState().watchSession('ses_w');
    unwatch();
    await vi.advanceTimersByTimeAsync(50);
    expect(listSessions).toHaveBeenCalledTimes(1);
    expect(useSessionStore.getState().sessions).toEqual([]);

    // Open and followed, its own read answers 404: it leaves the list and its page closes.
    useSessionStore.getState().setSessions([ses]);
    useNavigationStore.getState().setActivePage('sessions');
    useNavigationStore.getState().openSession('ses_w');
    const unwatch2 = useSessionStore.getState().watchSession('ses_w');
    handlers.get('ses_w')?.onEvent({ seq: 1, stream: 'session', type: 'turn_started' });
    await vi.advanceTimersByTimeAsync(50);
    expect(getSession).toHaveBeenCalledTimes(1);
    expect(useSessionStore.getState().sessions).toEqual([]);
    expect([useNavigationStore.getState().activeSessionId, useNavigationStore.getState().activePage]).toEqual([null, 'sessions']);
    unwatch2();
    stopGlobal();
  });

  it('reads a followed session the list leaves out again: gone (404) it closes, in a folder that cannot be opened (409) it stays', async () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    const handlers = new Map<SessionId, SessionEventHandlers>();
    const ses = makeSession({ id: 'ses_f', status: 'Running', project_id: 'prj_a' });
    let answer = new Spec002ApiError(409, 'Workspace folder is missing');
    const getSession = vi.fn((_id: SessionId, _project?: string | null) => Promise.reject(answer));
    useSessionStore.getState().setSessions([ses]);
    useSessionStore.getState().setClient(makeClient({
      listSessions: vi.fn(() => Promise.resolve([])), getSession, listAttention: vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] })),
      connectSessionEvents: (sessionId, h): (() => void) => { handlers.set(sessionId, h); return (): void => { handlers.delete(sessionId); }; },
    }));
    useSessionStore.getState().setEventStreamClient(streamOf(sockets));
    const stopGlobal = useSessionStore.getState().watchGlobalSessions();
    sockets[0]?.open();
    useNavigationStore.getState().openSession('ses_f');
    const unwatch = useSessionStore.getState().watchSession('ses_f');
    const frame = (seq: number): void => { sockets[0]?.emit({ seq, ts_utc_ms: 100, session_id: 'ses_x', payload: { stream: 'session', event: { type: 'session_paused' } } }); };
    frame(1);
    await vi.advanceTimersByTimeAsync(50);
    // Its own read names its project, so a 404 there means gone; a 409 keeps it.
    expect(getSession).toHaveBeenLastCalledWith('ses_f', 'prj_a');
    expect([useSessionStore.getState().sessions.map((s) => s.id), useNavigationStore.getState().activeSessionId]).toEqual([['ses_f'], 'ses_f']);
    answer = new Spec002ApiError(404, 'Session not found');
    frame(2);
    await vi.advanceTimersByTimeAsync(50);
    expect(getSession).toHaveBeenCalledTimes(2);
    expect([useSessionStore.getState().sessions, useNavigationStore.getState().activeSessionId]).toEqual([[], null]);
    unwatch();
    stopGlobal();
  });

  it('keeps a failed list load\'s error until the list answers again, then clears only that one', async () => {
    vi.useFakeTimers();
    const sockets: FakeEventSocket[] = [];
    let fail = true;
    const listSessions = vi.fn(() => (fail ? Promise.reject(new Error('Could not read the sessions')) : Promise.resolve([])));
    useSessionStore.getState().setClient(makeClient({ listSessions, listAttention: vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] })) }));
    useSessionStore.getState().setEventStreamClient(streamOf(sockets));
    await useSessionStore.getState().loadSessions();
    expect(useSessionStore.getState().errorMessage).toContain('Could not read the sessions');
    const stopGlobal = useSessionStore.getState().watchGlobalSessions();
    sockets[0]?.open();
    fail = false;
    sockets[0]?.emit({ seq: 1, ts_utc_ms: 100, session_id: 'ses_x', payload: { stream: 'session', event: { type: 'session_paused' } } });
    await vi.advanceTimersByTimeAsync(50);
    expect(listSessions).toHaveBeenCalledTimes(2);
    expect(useSessionStore.getState().errorMessage).toBeNull();
    // A list error replaced by another one: the list answering again leaves the other one.
    fail = true;
    await useSessionStore.getState().loadSessions();
    useSessionStore.setState({ errorMessage: 'Could not move the card' });
    fail = false;
    sockets[0]?.emit({ seq: 2, ts_utc_ms: 200, session_id: 'ses_x', payload: { stream: 'session', event: { type: 'session_resumed' } } });
    await vi.advanceTimersByTimeAsync(50);
    expect(listSessions).toHaveBeenCalledTimes(4);
    expect(useSessionStore.getState().errorMessage).toBe('Could not move the card');
    stopGlobal();
  });
});

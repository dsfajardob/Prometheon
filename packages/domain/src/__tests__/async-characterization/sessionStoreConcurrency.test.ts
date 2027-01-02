import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CreateSessionRequest,
  FolderDeliveryStatus,
  OpenGate,
  RecoveryBannerSummary,
  Session,
  SessionId,
  SessionPlanResponse,
  YoloConfig,
} from '@prometheon/contracts';
import type { AttentionLists } from '../../attentionApiClient';
import { WS_CLOSE_CODE_LAGGED, createEventStreamClient } from '../../eventStreamClient';
import type { EventWebSocketLike } from '../../eventStreamClient';
import { useSessionStore } from '../../sessionStore';
import { GateConflictError, createSpec003ApiClient } from '../../spec003ApiClient';
import type { SessionEventHandlers, Spec003ApiClient } from '../../spec003ApiClient';
import { makeSession, makeTurn } from '../../testing/sessionFixtures';
import { Spec002ApiError } from '../../wireHelpers';

class FakeSocket implements EventWebSocketLike {
  readonly url: string;
  readyState = 0;
  readonly closeCalls: number[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();

  constructor(url: string) {
    this.url = url;
  }

  send(_data: string): void {}

  close(code?: number): void {
    this.readyState = 3;
    this.closeCalls.push(code ?? 0);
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
    for (const listener of [...(this.listeners.get('message') ?? [])]) listener(payload);
  }

  drop(code: number): void {
    this.readyState = 3;
    for (const listener of [...(this.listeners.get('close') ?? [])]) listener({ code });
  }
}

function makeCreateRequest(title: string): CreateSessionRequest {
  return {
    title,
    brief: `Brief for ${title}`,
    yolo_enabled: false,
    turns: [],
  };
}

function makePlanResponse(sessionId: SessionId, label: string): SessionPlanResponse {
  return {
    session_id: sessionId,
    waves: [],
    edges: [],
    critical_path_codes: [label],
    later_codes: [],
    waiting_on_blocked_codes: [],
  };
}

function makeFolderDelivery(folderId: string, undeliveredCount: number): FolderDeliveryStatus {
  return {
    folder_id: folderId,
    delivered: [],
    undelivered: Array.from({ length: undeliveredCount }, (_, i) => `crd_${String(i + 1)}`),
    unverified_by_integration: false,
  };
}

function makeClient(overrides: Partial<Spec003ApiClient> = {}): Spec003ApiClient {
  return {
    ...createSpec003ApiClient('http://127.0.0.1:4321'),
    ...overrides,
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

describe('Phase 3 characterization — sessionStore creation, restoration, switching & cancellation flows', () => {
  it('creates sessions via daemon, re-throws Spec002ApiError without corrupting list, and falls back locally on network failure', async () => {
    const existing = makeSession({ id: 'ses_existing', title: 'Existing' });
    useSessionStore.getState().setSessions([existing]);

    // 1. Successful daemon creation prepends without disturbing existing sessions.
    const createdByDaemon = makeSession({ id: 'ses_daemon_1', title: 'Created on daemon', status: 'Running' });
    const okClient = makeClient({
      createSession: vi.fn(() => Promise.resolve(createdByDaemon)),
    });
    const created = await useSessionStore.getState().createSession(makeCreateRequest('Created on daemon'), okClient);
    expect(created.id).toBe('ses_daemon_1');
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_daemon_1', 'ses_existing']);

    // 2. Daemon 422 Spec002ApiError records errorMessage, re-throws, and leaves sessions untouched.
    const refusingClient = makeClient({
      createSession: vi.fn(() => Promise.reject(new Spec002ApiError(422, 'Secret detected in brief'))),
    });
    await expect(
      useSessionStore.getState().createSession(makeCreateRequest('Bad brief'), refusingClient),
    ).rejects.toThrow('Secret detected in brief');
    expect(useSessionStore.getState().errorMessage).toBe('Secret detected in brief');
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_daemon_1', 'ses_existing']);

    // 3. Network error (non-Spec002ApiError) falls back to local session creation cleanly.
    const offlineClient = makeClient({
      createSession: vi.fn(() => Promise.reject(new TypeError('Failed to fetch'))),
    });
    const localFallback = await useSessionStore.getState().createSession(makeCreateRequest('Offline session'), offlineClient);
    expect(localFallback.id.startsWith('ses_')).toBe(true);
    expect(localFallback.title).toBe('Offline session');
    expect(useSessionStore.getState().sessions).toHaveLength(3);
  });

  it('restores sessions via loadSessions preserving active_nodes/card_progress, and preserves previous sessions on fetch failure', async () => {
    const withDerived = makeSession({
      id: 'ses_restore',
      title: 'Before refresh',
      status: 'Running',
      active_nodes: [{ node_id: 'n1', card_ids: ['crd_1'], active_count: 1 }],
      turns: [
        makeTurn({
          id: 'trn_1',
          session_id: 'ses_restore',
          card_progress: { moved_on: 2, selected: 5 },
        }),
      ],
    });
    useSessionStore.getState().setSessions([withDerived]);

    // List endpoint omits active_nodes & card_progress; store preserves previously read values.
    const listedSession = makeSession({
      id: 'ses_restore',
      title: 'After refresh',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_1', session_id: 'ses_restore' })],
    });
    const listClient = makeClient({
      listSessions: vi.fn(() => Promise.resolve([listedSession])),
    });
    await useSessionStore.getState().loadSessions(listClient);

    const restored = useSessionStore.getState().sessions[0];
    expect(restored?.title).toBe('After refresh');
    expect(restored?.active_nodes).toEqual([{ node_id: 'n1', card_ids: ['crd_1'], active_count: 1 }]);
    expect(restored?.turns[0]?.card_progress).toEqual({ moved_on: 2, selected: 5 });
    expect(useSessionStore.getState().loading).toBe(false);
    expect(useSessionStore.getState().errorMessage).toBeNull();

    // Failed loadSessions keeps previously loaded sessions, clears loading, and sets errorMessage.
    const failingClient = makeClient({
      listSessions: vi.fn(() => Promise.reject(new Error('Daemon unreachable'))),
    });
    await useSessionStore.getState().loadSessions(failingClient);
    expect(useSessionStore.getState().loading).toBe(false);
    expect(useSessionStore.getState().errorMessage).toBe('Daemon unreachable');
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_restore']);
  });

  it('handles pause/resume/cancel control flows, 409 conflicts, recovery banner updates, and deleteSession error preservation', async () => {
    const running = makeSession({ id: 'ses_ctrl', status: 'Running' });
    const cancelled = makeSession({ id: 'ses_ctrl', status: 'Cancelled' });
    const other = makeSession({ id: 'ses_keep', status: 'Paused' });
    useSessionStore.getState().setSessions([running, other]);

    const banner: RecoveryBannerSummary = {
      sessions: [
        { session_id: 'ses_ctrl', title: 'Ctrl', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 100 },
        { session_id: 'ses_keep', title: 'Keep', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 100 },
      ],
      triggers_suspended: false,
    };
    useSessionStore.setState({ recoveryBanner: banner });

    // 409 conflict on cancel records lastControlConflict without corrupting session status.
    const conflictClient = makeClient({
      controlSession: vi.fn(() => Promise.reject(new Spec002ApiError(409, 'Session already finished'))),
    });
    expect(await useSessionStore.getState().controlSession('ses_ctrl', 'cancel', conflictClient)).toBe(false);
    expect(useSessionStore.getState().lastControlConflict).toBe(true);
    expect(useSessionStore.getState().errorMessage).toBe('Session already finished');
    expect(useSessionStore.getState().sessions.find((s) => s.id === 'ses_ctrl')?.status).toBe('Running');

    // Successful cancel clears lastControlConflict, updates status, and removes ses_ctrl from recoveryBanner.
    const cancelClient = makeClient({
      controlSession: vi.fn(() => Promise.resolve(cancelled)),
    });
    expect(await useSessionStore.getState().controlSession('ses_ctrl', 'cancel', cancelClient)).toBe(true);
    expect(useSessionStore.getState().lastControlConflict).toBe(false);
    expect(useSessionStore.getState().sessions.find((s) => s.id === 'ses_ctrl')?.status).toBe('Cancelled');
    expect(useSessionStore.getState().recoveryBanner?.sessions.map((s) => s.session_id)).toEqual(['ses_keep']);

    // Failed deleteSession (409/422) preserves session list and surfaces errorMessage.
    const deleteFailClient = makeClient({
      deleteSession: vi.fn(() => Promise.reject(new Spec002ApiError(409, 'Session has active child runs'))),
    });
    expect(await useSessionStore.getState().deleteSession('ses_ctrl', deleteFailClient)).toBe(false);
    expect(useSessionStore.getState().errorMessage).toBe('Session has active child runs');
    expect(useSessionStore.getState().sessions).toHaveLength(2);

    // Successful deleteSession removes only the targeted session.
    const deleteOkClient = makeClient({
      deleteSession: vi.fn(() => Promise.resolve()),
    });
    expect(await useSessionStore.getState().deleteSession('ses_ctrl', deleteOkClient)).toBe(true);
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toEqual(['ses_keep']);
  });
});

describe('Phase 3 characterization — sessionStore concurrency, reversed-order responses & serialization', () => {
  it('loadPlan ignores reversed-order stale responses and stale rejections once a newer read starts', async () => {
    let resolveFirst: (v: SessionPlanResponse) => void = (): void => {};
    let resolveSecond: (v: SessionPlanResponse) => void = (): void => {};
    let rejectThird: (err: Error) => void = (): void => {};
    let resolveFourth: (v: SessionPlanResponse) => void = (): void => {};
    let call = 0;

    const client = makeClient({
      getSessionPlan: vi.fn((): Promise<SessionPlanResponse> => {
        call += 1;
        return new Promise<SessionPlanResponse>((resolve, reject) => {
          if (call === 1) resolveFirst = resolve;
          else if (call === 2) resolveSecond = resolve;
          else if (call === 3) rejectThird = reject;
          else resolveFourth = resolve;
        });
      }),
    });

    // Two overlapping reads for ses_plan: #2 resolves first, then #1 resolves late and MUST be discarded.
    const p1 = useSessionStore.getState().loadPlan('ses_plan', client);
    const p2 = useSessionStore.getState().loadPlan('ses_plan', client);

    resolveSecond(makePlanResponse('ses_plan', 'NEW_PLAN'));
    expect(await p2).toBeNull();
    expect(useSessionStore.getState().plans['ses_plan']?.critical_path_codes).toEqual(['NEW_PLAN']);

    resolveFirst(makePlanResponse('ses_plan', 'STALE_PLAN'));
    expect(await p1).toBeNull();
    expect(useSessionStore.getState().plans['ses_plan']?.critical_path_codes).toEqual(['NEW_PLAN']);

    // Stale read #3 fails AFTER read #4 starts and succeeds -> stale rejection returns null and does not clobber #4.
    const p3 = useSessionStore.getState().loadPlan('ses_plan', client);
    const p4 = useSessionStore.getState().loadPlan('ses_plan', client);

    resolveFourth(makePlanResponse('ses_plan', 'LATEST_PLAN'));
    expect(await p4).toBeNull();
    rejectThird(new Error('stale network failure'));
    expect(await p3).toBeNull();
    expect(useSessionStore.getState().plans['ses_plan']?.critical_path_codes).toEqual(['LATEST_PLAN']);
  });

  it('loadDeliveryStatus serializes overlapping reads per session so stale responses never win and recovers after error', async () => {
    let resolveFirst: (v: FolderDeliveryStatus[]) => void = (): void => {};
    let call = 0;
    const client = makeClient({
      getDeliveryStatus: vi.fn((): Promise<FolderDeliveryStatus[]> => {
        call += 1;
        if (call === 1) {
          return new Promise<FolderDeliveryStatus[]>((resolve) => { resolveFirst = resolve; });
        }
        if (call === 2) {
          return Promise.reject(new Error('git status locked'));
        }
        return Promise.resolve([makeFolderDelivery('fld_1', 3)]);
      }),
    });

    // Three overlapping calls trigger call 1 immediately and coalesce calls 2 & 3 into a single trailing call 2.
    const r1 = useSessionStore.getState().loadDeliveryStatus('ses_del', client);
    const r2 = useSessionStore.getState().loadDeliveryStatus('ses_del', client);
    const r3 = useSessionStore.getState().loadDeliveryStatus('ses_del', client);
    expect(client.getDeliveryStatus).toHaveBeenCalledTimes(1);

    resolveFirst([makeFolderDelivery('fld_1', 1)]);
    await Promise.all([r1, r2, r3]);
    // Coalesced into 2 total calls (not 3), and call 2 failure records error while keeping last good folders.
    expect(client.getDeliveryStatus).toHaveBeenCalledTimes(2);
    expect(useSessionStore.getState().deliveries['ses_del']?.folders?.[0]?.undelivered).toHaveLength(1);
    expect(useSessionStore.getState().deliveries['ses_del']?.error).toBe('git status locked');

    // Subsequent read clears error and updates folders cleanly.
    await useSessionStore.getState().loadDeliveryStatus('ses_del', client);
    expect(useSessionStore.getState().deliveries['ses_del']?.error).toBeNull();
    expect(useSessionStore.getState().deliveries['ses_del']?.folders?.[0]?.undelivered).toHaveLength(3);
  });

  it('flipSessionYolo serializes rapid flips per session, handles 409 by refetching, and recovers cleanly', async () => {
    const initial = makeSession({ id: 'ses_yolo', status: 'Running', yolo_enabled: false });
    useSessionStore.getState().setSessions([initial]);

    let resolveFirstPatch: (v: Session) => void = (): void => {};
    const sentPayloads: YoloConfig[] = [];
    let patchCall = 0;

    const getSession = vi.fn(() => Promise.resolve({ ...initial, yolo_enabled: false, yolo: null }));
    const updateSessionYolo = vi.fn((_id: SessionId, req: { readonly yolo: YoloConfig }) => {
      patchCall += 1;
      sentPayloads.push(req.yolo);
      if (patchCall === 1) {
        return new Promise<Session>((resolve) => { resolveFirstPatch = resolve; });
      }
      if (patchCall === 2) {
        return Promise.reject(new Spec002ApiError(409, 'busy'));
      }
      return Promise.resolve({ ...initial, yolo_enabled: true, yolo: req.yolo });
    });
    const client = makeClient({ updateSessionYolo, getSession });

    // Click 1 starts PATCH #1; Click 2 while PATCH #1 is in flight queues without issuing a concurrent PATCH.
    const p1 = useSessionStore.getState().flipSessionYolo('ses_yolo', 'approve_output', true, client);
    const p2 = useSessionStore.getState().flipSessionYolo('ses_yolo', 'auto_answer_questions', true, client);
    expect(updateSessionYolo).toHaveBeenCalledTimes(1);

    resolveFirstPatch({
      ...initial,
      yolo_enabled: true,
      yolo: { auto_resolve_gates: ['approve_output'], auto_answer_questions: false },
    });
    await Promise.all([p1, p2]);

    // PATCH #2 ran sequentially with combined switches, hit 409 -> recorded yoloErrors and refetched session.
    expect(updateSessionYolo).toHaveBeenCalledTimes(2);
    expect(sentPayloads[0]?.auto_resolve_gates).toEqual(['approve_output']);
    expect(sentPayloads[1]?.auto_resolve_gates).toEqual(['approve_output']);
    expect(sentPayloads[1]?.auto_answer_questions).toBe(true);
    expect(useSessionStore.getState().yoloErrors['ses_yolo']).toContain('busy');
    expect(getSession).toHaveBeenCalledTimes(1);

    // Next flip succeeds and clears yoloErrors.
    await useSessionStore.getState().flipSessionYolo('ses_yolo', 'approve_output', true, client);
    expect(useSessionStore.getState().yoloErrors['ses_yolo']).toBeUndefined();
    expect(useSessionStore.getState().sessions[0]?.yolo_enabled).toBe(true);
  });

  it('decideGate reloads gates and session on 409 stale/closed conflicts without corrupting state', async () => {
    const ses = makeSession({ id: 'ses_gate', status: 'NeedsYou', current_round: 2 });
    useSessionStore.getState().setSessions([ses]);
    const gate: OpenGate = {
      gate_id: 'gat_1',
      session_id: 'ses_gate',
      kind: 'approve_output',
      version: 1,
      prompt: 'Approve output?',
      opened_at_utc_ms: 100,
    };
    const refreshedGate: OpenGate = { ...gate, version: 2 };

    const client = makeClient({
      decideGate: vi.fn(() => Promise.reject(
        new GateConflictError({ reason: 'stale', error: 'Gate version changed', current_version: 2 }),
      )),
      listAttention: vi.fn((): Promise<AttentionLists> => Promise.resolve({
        items: [{
          id: 'att_gat_1',
          kind: 'HumanReviewGate',
          session_id: 'ses_gate',
          session_title: ses.title,
          project_name: ses.project_name,
          sentence: 'Approve output?',
          action_label: 'Approve',
          waiting_since_utc_ms: 100,
          gate: refreshedGate,
        }],
        notices: [],
        activity: [],
      })),
      getSession: vi.fn(() => Promise.resolve(ses)),
    });

    const ok = await useSessionStore.getState().decideGate(gate, { decision: 'approve' }, client);
    expect(ok).toBe(false);
    expect(useSessionStore.getState().lastGateConflictReason).toBe('stale');
    expect(useSessionStore.getState().gateNotice?.gateId).toBe('gat_1');
    expect(useSessionStore.getState().gates?.[0]?.version).toBe(2);
  });
});

describe('Phase 3 characterization — sessionStore streaming isolation, coalescing & lag resync', () => {
  it('isolates watchSession state across sessions, coalesces bursts into a single getSession read, and resyncs on global lag 1013', async () => {
    vi.useFakeTimers();
    const handlersBySession = new Map<SessionId, SessionEventHandlers>();
    const unsubscribedSessions: SessionId[] = [];
    const globalSockets: FakeSocket[] = [];

    const sesA = makeSession({
      id: 'ses_A',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_a', session_id: 'ses_A', status: 'Pending' })],
    });
    const sesB = makeSession({
      id: 'ses_B',
      status: 'Running',
      turns: [makeTurn({ id: 'trn_b', session_id: 'ses_B', status: 'Pending' })],
    });
    useSessionStore.getState().setSessions([sesA, sesB]);

    const getSession = vi.fn((sessionId: SessionId) => Promise.resolve(
      sessionId === 'ses_A' ? { ...sesA, title: 'A refreshed' } : { ...sesB, title: 'B refreshed' },
    ));
    const listSessions = vi.fn(() => Promise.resolve([sesA, sesB]));
    const listAttention = vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] }));

    const client = makeClient({
      getSession,
      listSessions,
      listAttention,
      connectSessionEvents: (sessionId, handlers): (() => void) => {
        handlersBySession.set(sessionId, handlers);
        return (): void => {
          unsubscribedSessions.push(sessionId);
          handlersBySession.delete(sessionId);
        };
      },
    });
    const eventStreamClient = createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      laggedReconnectDelayMs: 10,
      webSocketFactory: (url): EventWebSocketLike => {
        const socket = new FakeSocket(url);
        globalSockets.push(socket);
        return socket;
      },
    });

    useSessionStore.getState().setClient(client);
    useSessionStore.getState().setEventStreamClient(eventStreamClient);

    const unwatchA = useSessionStore.getState().watchSession('ses_A');
    const unwatchB = useSessionStore.getState().watchSession('ses_B');
    const unwatchGlobal = useSessionStore.getState().watchGlobalSessions();

    // Burst of 5 events on ses_A coalesces into ONE getSession('ses_A') read and never mutates ses_B's queue/treeEvents.
    const hA = handlersBySession.get('ses_A');
    hA?.onEvent({ seq: 1, stream: 'session', type: 'node_queue_updated', queue: { runId: 'r1', nodeId: 'n1', position: 1 } });
    hA?.onEvent({ seq: 2, stream: 'session', type: 'child_session_started' });
    hA?.onEvent({ seq: 3, stream: 'session', type: 'turn_started' });
    hA?.onEvent({
      seq: 4,
      stream: 'session',
      type: 'card_moved',
      cardMoved: { cardId: 'c1', from: 'Backlog', to: 'InProgress', reason: null, comment: null, atUtcMs: 10 },
    });
    hA?.onEvent({ seq: 5, stream: 'session', type: 'turn_finished' });

    await vi.advanceTimersByTimeAsync(20);
    expect(getSession).toHaveBeenCalledTimes(1);
    expect(getSession).toHaveBeenCalledWith('ses_A', null);
    expect(useSessionStore.getState().queuedNodes['ses_A']).toEqual([{ runId: 'r1', nodeId: 'n1', position: 1 }]);
    expect(useSessionStore.getState().queuedNodes['ses_B']).toBeUndefined();
    expect(useSessionStore.getState().treeEvents['ses_A']).toBe(1);
    expect(useSessionStore.getState().treeEvents['ses_B']).toBeUndefined();
    expect(useSessionStore.getState().cardMoves['ses_A']?.['c1']?.to).toBe('InProgress');
    expect(useSessionStore.getState().cardMoves['ses_B']).toBeUndefined();

    // Global event for ses_B patches ONLY ses_B's turn status, leaving ses_A untouched.
    globalSockets[0]?.open();
    globalSockets[0]?.emit({
      seq: 1,
      ts_utc_ms: 100,
      session_id: 'ses_B',
      turn_id: 'trn_b',
      payload: { stream: 'session', event: { type: 'turn_started', turn_id: 'trn_b' } },
    });
    expect(useSessionStore.getState().sessions.find((s) => s.id === 'ses_B')?.turns[0]?.status).toBe('Running');
    expect(useSessionStore.getState().sessions.find((s) => s.id === 'ses_A')?.turns[0]?.status).toBe('Pending');

    await vi.advanceTimersByTimeAsync(20);
    const listCallsBeforeLag = listSessions.mock.calls.length;

    // Global lagged close 1013 triggers coalesced listSessions resync.
    globalSockets[0]?.drop(WS_CLOSE_CODE_LAGGED);
    await vi.advanceTimersByTimeAsync(20);
    expect(listSessions.mock.calls.length).toBeGreaterThan(listCallsBeforeLag);

    // Note (Phase 8 findings, D-005):
    // 1. `loadSessions`, `loadHeldBreakpoints`, and `loadOwnerRoutes` lack monotonic request counters,
    //    so overlapping calls completing out of order can overwrite newer state.
    // 2. `watchSession` and `watchGlobalSessions` schedule `nextFrame` (`rAF`/`setTimeout(16)`) without
    //    cancelling the handle on unwatch; tearing down cleanly here after timers settle verifies zero leak.
    unwatchA();
    unwatchB();
    unwatchGlobal();
    expect(unsubscribedSessions.sort()).toEqual(['ses_A', 'ses_B']);
  });
});

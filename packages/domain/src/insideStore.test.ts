import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { InsideChangedEvent, InvocationRecord, RunProcessRecord, SessionId, SubRunLive, SubRunRecord } from '@prometheon/contracts';
import { createEventStreamClient, type EventWebSocketLike } from './eventStreamClient';
import type { InsideReadState, InvocationInsideRead } from './insideRun';
import { useRunTelemetryStore } from './runTelemetryStore';
import { useSessionStore } from './sessionStore';
import { createSpec003ApiClient } from './spec003ApiClient';

class FakeSocket implements EventWebSocketLike {
  readyState = 0;
  readonly closeCalls: number[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
  send(): void {}
  close(code?: number): void { this.readyState = 3; this.closeCalls.push(code ?? 0); }
  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  open(): void { this.readyState = 1; for (const l of this.listeners.get('open') ?? []) l({}); }
  emit(frame: unknown): void { for (const l of this.listeners.get('message') ?? []) l({ data: JSON.stringify(frame) }); }
  drop(code: number): void { this.readyState = 3; for (const l of this.listeners.get('close') ?? []) l({ code }); }
}

const SESSION: SessionId = 'ses_inside';
const OTHER: SessionId = 'ses_other';
let sockets: FakeSocket[] = [];
let seq = 0;
const at = (i: number): FakeSocket => { const s = sockets[i]; if (s === undefined) throw new Error(`no socket ${String(i)}`); return s; };
const opened: Array<() => void> = [];
const keep = (release: () => void): (() => void) => { opened.push(release); return release; };
const reads: Array<{ readonly id: string; readonly resolve: (answer: InvocationInsideRead) => void; readonly reject: (err: Error) => void }> = [];
const getInvocationInside = vi.fn((id: string): Promise<InvocationInsideRead> =>
  new Promise((resolve, reject) => { reads.push({ id, resolve, reject }); }));
const flush = async (): Promise<void> => { await new Promise<void>((resolve) => { setTimeout(resolve, 0); }); };
const inside = (id: string): InsideReadState | undefined => useRunTelemetryStore.getState().insideByInvocationId[id];
const ids = (id: string): readonly string[] => {
  const state = inside(id);
  return state?.status === 'ready' ? (state.inside.sub_runs ?? []).map((r) => `${r.id}:${String(r.state)}`) : [];
};

const subRun = (id: string, state: SubRunRecord['state'], invocationId = 'inv_a'): SubRunRecord =>
  ({ id, invocation_id: invocationId, depth: 1, state, mode: 'sync', started_at_utc_ms: 1, tokens_incomplete: false });
const answer = (invocationId: string, subRuns: SubRunRecord[]): InvocationInsideRead => ({
  invocation_id: invocationId, recorded: true, cli_reports_sub_agents: true, started_while_off: false, sub_runs: subRuns, processes: [], processes_more: 0,
});
const durable = (session: SessionId, invocationId: string, event: Readonly<Record<string, unknown>>): unknown => {
  seq += 1;
  return { seq, ts_utc_ms: 3, session_id: session, invocation_id: invocationId, payload: { stream: 'session', event } };
};
const subagent = (type: 'subagent_started' | 'subagent_ended', record: SubRunRecord | null, session: SessionId = SESSION): unknown =>
  durable(session, record?.invocation_id ?? 'inv_a', {
    type, parent_invocation_id: record?.invocation_id ?? 'inv_a', subagent_id: record?.id ?? 'sr_x', succeeded: true, ...(record === null ? {} : { sub_run: record }),
  });
const PROCESS: RunProcessRecord = { pid: 42, kind: 'server', command: 'node', first_seen_utc_ms: 1, last_seen_utc_ms: 9, left_running: true };
const finished = (invocationId: string): unknown =>
  durable(SESSION, invocationId, { type: 'invocation_finished', invocation_id: invocationId, run_id: 'run_1', node_id: 'n1', succeeded: true, duration_ms: 5 });
const frame = (invocationId: string, body: InsideChangedEvent, session: SessionId = SESSION): unknown =>
  ({ seq: 0, ts_utc_ms: 1, invocation_id: invocationId, session_id: session, payload: { type: 'inside_changed', ...body } });

beforeEach(() => {
  sockets = [];
  reads.length = 0;
  getInvocationInside.mockClear();
  useSessionStore.getState().setClient({
    ...createSpec003ApiClient('http://127.0.0.1:4321'), getInvocationInside, listSessionInvocations: async (): Promise<InvocationRecord[]> => [],
  });
  useSessionStore.getState().setEventStreamClient(createEventStreamClient({
    baseUrl: 'http://127.0.0.1:4321', laggedReconnectDelayMs: 0,
    webSocketFactory: (): EventWebSocketLike => { const s = new FakeSocket(); sockets.push(s); return s; },
  }));
});

afterEach(() => {
  for (const release of opened.splice(0)) release();
  useSessionStore.getState().reset();
});

describe('useRunTelemetryStore inside of a run', () => {
  it('keeps the sub-agents at work beside the progress of a followed invocation, and drops them at its end and with its last watch', () => {
    const { watchLiveInvocation, watchLiveSession } = useRunTelemetryStore.getState();
    keep(watchLiveInvocation(SESSION, 'inv_a'));
    const releaseB = keep(watchLiveInvocation(SESSION, 'inv_b'));
    keep(watchLiveSession(OTHER));
    at(0).open();
    at(1).open();
    const live = (id: string): InsideChangedEvent | undefined => useRunTelemetryStore.getState().liveInsideByInvocationId[id];
    const working: SubRunLive[] = [{ sub_run_id: 'sr_1', state: { kind: 'thinking' } }, { sub_run_id: 'sr_2', state: { kind: 'tool_call', tool_name: 'Bash' }, last_action: 'Bash ls' }];
    at(0).emit(frame('inv_a', { active_subagents: 2, working }));
    at(0).emit({ seq: 0, ts_utc_ms: 1, invocation_id: 'inv_a', session_id: SESSION, payload: { type: 'progress', elapsed_ms: 500, last_action: 'Read a.ts' } });
    at(0).emit(frame('inv_b', { active_subagents: 1 }));
    at(1).emit(frame('inv_b', { active_subagents: 9 }, OTHER));
    expect(live('inv_a')).toEqual({ active_subagents: 2, working });
    expect(useRunTelemetryStore.getState().liveByInvocationId['inv_a']?.lastAction).toBe('Read a.ts');
    expect(live('inv_b')).toEqual({ active_subagents: 1, working: [] });

    at(0).emit(finished('inv_a'));
    at(0).emit(frame('inv_a', { active_subagents: 1 }));
    expect(live('inv_a')).toBeUndefined();
    releaseB();
    expect(live('inv_b')).toBeUndefined();
  });

  it('reads once for two watches, keeps the read until the last release, and a release called twice does nothing', async () => {
    const watchInside = useRunTelemetryStore.getState().watchInvocationInside;
    const graph = keep(watchInside(SESSION, 'inv_a')), inspector = keep(watchInside(SESSION, 'inv_a'));
    expect(getInvocationInside).toHaveBeenCalledTimes(1);
    expect(inside('inv_a')).toEqual({ status: 'loading' });
    reads[0]?.resolve(answer('inv_a', [subRun('sr_1', 'done')]));
    await flush();
    expect(ids('inv_a')).toEqual(['sr_1:done']);
    graph();
    graph();
    expect(ids('inv_a')).toEqual(['sr_1:done']);
    inspector();
    expect(inside('inv_a')).toBeUndefined();
    expect(at(0).closeCalls).toEqual([1000]);
  });

  it('drops an answer that comes after the view left, and says when the inside cannot be read', async () => {
    const watchInside = useRunTelemetryStore.getState().watchInvocationInside;
    keep(watchInside(SESSION, 'inv_a'))();
    reads[0]?.resolve(answer('inv_a', [subRun('sr_1', 'done')]));
    const failing = keep(watchInside(SESSION, 'inv_b'));
    reads[1]?.reject(new Error('HTTP 404'));
    await flush();
    expect(inside('inv_a')).toBeUndefined();
    expect(inside('inv_b')).toEqual({ status: 'failed', message: 'HTTP 404' });
    failing();
    expect(useRunTelemetryStore.getState().insideByInvocationId).toEqual({});
  });

  it('lays the events of a read in flight over its answer in order, then follows the session, and ignores other sessions and invocations', async () => {
    keep(useRunTelemetryStore.getState().watchInvocationInside(SESSION, 'inv_a'));
    keep(useRunTelemetryStore.getState().watchLiveSession(OTHER));
    at(0).open();
    at(1).open();
    at(0).emit(subagent('subagent_started', subRun('sr_new', 'working')));
    at(0).emit(subagent('subagent_ended', subRun('sr_new', 'done')));
    at(0).emit(subagent('subagent_started', subRun('sr_old', 'working')));
    at(0).emit(durable(SESSION, 'inv_a', { type: 'process_left_running', invocation_id: 'inv_a', process: PROCESS }));
    at(0).emit(subagent('subagent_started', subRun('sr_b', 'working', 'inv_b')));
    at(1).emit(subagent('subagent_started', subRun('sr_far', 'working'), OTHER));
    reads[0]?.resolve(answer('inv_a', [subRun('sr_old', 'done')]));
    await flush();
    expect(ids('inv_a')).toEqual(['sr_old:done', 'sr_new:done']);
    const state = inside('inv_a');
    expect(state?.status === 'ready' ? state.inside.processes : null).toEqual([PROCESS]);

    at(0).emit(subagent('subagent_started', subRun('sr_3', 'starting')));
    at(1).emit(subagent('subagent_ended', subRun('sr_3', 'failed'), OTHER));
    expect(ids('inv_a')).toEqual(['sr_old:done', 'sr_new:done', 'sr_3:starting']);
    expect(getInvocationInside).toHaveBeenCalledTimes(1);
    at(0).emit(subagent('subagent_ended', null));
    expect(getInvocationInside).toHaveBeenCalledTimes(2);
  });

  it('reads a followed, watched inside again when a frame counts more kept processes than its answer holds', async () => {
    const { watchLiveInvocation, watchInvocationInside } = useRunTelemetryStore.getState();
    keep(watchLiveInvocation(SESSION, 'inv_a'));
    keep(watchInvocationInside(SESSION, 'inv_a'));
    at(0).open();
    reads[0]?.resolve({ ...answer('inv_a', []), processes: [PROCESS] });
    await flush();
    at(0).emit(frame('inv_a', { active_subagents: 0, processes_kept: 1 }));
    expect(getInvocationInside).toHaveBeenCalledTimes(1);
    at(0).emit(frame('inv_a', { active_subagents: 0, processes_kept: 2 }));
    expect(getInvocationInside).toHaveBeenCalledTimes(2);
    expect(useRunTelemetryStore.getState().liveInsideByInvocationId['inv_a']).toEqual({ active_subagents: 0, working: [], processes_kept: 2 });
  });

  it('reads again after a lag, drops the older read, lays what came since over the new answer, and reads once more at the end', async () => {
    keep(useRunTelemetryStore.getState().watchInvocationInside(SESSION, 'inv_a'));
    at(0).open();
    at(0).drop(1013);
    await vi.waitFor(() => { expect(sockets).toHaveLength(2); });
    at(1).open();
    expect(getInvocationInside).toHaveBeenCalledTimes(2);
    at(1).emit(subagent('subagent_started', subRun('sr_3', 'working')));
    reads[0]?.resolve(answer('inv_a', [subRun('sr_stale', 'done')]));
    reads[1]?.resolve(answer('inv_a', [subRun('sr_1', 'done'), subRun('sr_2', 'done')]));
    await flush();
    expect(ids('inv_a')).toEqual(['sr_1:done', 'sr_2:done', 'sr_3:working']);
    at(1).emit(finished('inv_a'));
    expect(getInvocationInside).toHaveBeenCalledTimes(3);
  });
});

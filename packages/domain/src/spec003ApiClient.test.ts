import { afterEach, describe, expect, it, vi } from 'vitest';
import { createEstimateApiClient } from './estimateApiClient';
import { createSpec003ApiClient, parseSession } from './spec003ApiClient';
import { makeSession } from './testing';

/** A wire session whose round team has one member of `role`. */
function withRole(role: unknown): unknown {
  const member = { node_id: 'web_dev', agent_name: 'Web Dev', role, card_ids: ['crd_1'] };
  return { ...makeSession({ id: 'ses_team' }), round_team: { round: 1, members: [member], off_round_node_ids: [] } };
}

describe('spec003ApiClient session estimates', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('keeps the first and the current estimate of a session, and leaves them out when absent', () => {
    const estimate = { duration_secs: { min: 600, max: 1800 }, cards: {}, unestimated_card_ids: ['crd_9'], computed_at_utc_ms: 7 };
    const parsed = parseSession({ ...makeSession({ id: 'ses_est' }), first_estimate: estimate, current_estimate: null });
    expect(parsed.first_estimate?.duration_secs).toEqual({ min: 600, max: 1800 });
    expect(parsed.first_estimate?.unestimated_card_ids).toEqual(['crd_9']);
    expect(parsed.current_estimate).toBeNull();
    expect('first_estimate' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
  });

  it('keeps the appetite chosen, the one resolved and when it was passed; refuses an unknown size', () => {
    const parsed = parseSession({ ...makeSession({ id: 'ses_app' }), appetite: 'auto', resolved_appetite: 'medium', appetite_warned_at_utc_ms: 9 });
    expect([parsed.appetite, parsed.resolved_appetite, parsed.appetite_warned_at_utc_ms]).toEqual(['auto', 'medium', 9]);
    expect('resolved_appetite' in parseSession(makeSession({ id: 'ses_none' }))).toBe(false);
    expect(() => parseSession({ ...makeSession({ id: 'ses_bad' }), appetite: 'huge' })).toThrow(/AppetiteChoice/);
  });

  it('reads the minutes of each appetite from both estimate answers, and leaves them out when absent', async () => {
    const policy = { small_minutes: 20, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.5 };
    const answers = [{ sizes: [], appetite_policy: policy }, { estimate: { duration_secs: { min: 0, max: 0 }, cards: {}, computed_at_utc_ms: 1 }, actuals: {}, appetite_policy: policy }, { sizes: [] }];
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(answers.shift())))));
    const client = createEstimateApiClient('http://127.0.0.1:1');
    expect((await client.preRun('flw', 'prj')).appetite_policy).toEqual(policy);
    expect((await client.session('ses')).appetite_policy).toEqual(policy);
    expect('appetite_policy' in await client.preRun('flw', 'prj')).toBe(false);
  });
});

describe('spec003ApiClient round team', () => {
  it('reads owner and verifier roles and refuses any other role', () => {
    expect(parseSession(withRole('owner')).round_team?.members[0]?.role).toBe('owner');
    expect(parseSession(withRole('verifier')).round_team?.members[0]?.role).toBe('verifier');
    for (const role of ['checker', 'Owner', null, undefined]) {
      expect(() => parseSession(withRole(role))).toThrow('Invalid RoundTeamRole for Session.round_team.members[0].role');
    }
  });
});

describe('spec003ApiClient running invocations', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('reads the kind of each running invocation and leaves it out when absent or unknown', async () => {
    const entry = (id: string, kind?: unknown): unknown => ({ invocation_id: id, node_id: 'n1', agent_id: 'agt_1', turn_id: 'trn_1', card_id: null, started_at_utc_ms: 1, ...(kind === undefined ? {} : { kind }) });
    const answer = [entry('inv_w', 'work'), entry('inv_c', 'consult'), entry('inv_old'), entry('inv_x', 'other')];
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(answer)))));
    const read = await createSpec003ApiClient('http://127.0.0.1:4321').listRunningInvocations?.('ses_run');
    expect(read?.map((r) => [r.invocation_id, r.kind])).toEqual([['inv_w', 'work'], ['inv_c', 'consult'], ['inv_old', undefined], ['inv_x', undefined]]);
  });
});

describe('spec003ApiClient session socket', () => {
  afterEach(() => { vi.useRealTimers(); });

  it('keeps trying at its longest delay once its attempts are spent, and takes events again when the socket opens', () => {
    vi.useFakeTimers();
    type Listener = (event: unknown) => void;
    const sockets: { readyState: number; listeners: Map<string, Listener[]>; emit: (type: string, event?: unknown) => void }[] = [];
    const client = createSpec003ApiClient('http://127.0.0.1:4321', {
      webSocketFactory: () => {
        const listeners = new Map<string, Listener[]>();
        const socket = {
          readyState: 0, listeners,
          close: (): void => {},
          addEventListener: (type: string, listener: Listener): void => { listeners.set(type, [...(listeners.get(type) ?? []), listener]); },
          emit: (type: string, event?: unknown): void => { for (const l of listeners.get(type) ?? []) l(event); },
        };
        sockets.push(socket);
        return socket;
      },
    });
    const events: number[] = [], states: string[] = [];
    client.connectSessionEvents?.('ses_away', { onEvent: (frame) => { events.push(frame.seq); }, onStateChange: (state) => { states.push(state); } });
    // The daemon is gone for well past the old limit of 8 attempts (23 s): it still tries every 5 s.
    for (let attempt = 0; attempt < 12; attempt += 1) {
      sockets.at(-1)?.emit('close');
      vi.advanceTimersByTime(5_000);
    }
    expect(sockets).toHaveLength(13);
    expect(states).toContain('error');
    sockets.at(-1)?.emit('open');
    sockets.at(-1)?.emit('message', { data: JSON.stringify({ seq: 4, ts_utc_ms: 1, payload: { stream: 'session', event: { type: 'session_resumed' } } }) });
    expect([events, states.at(-1)]).toEqual([[4], 'connected']);
  });
});

import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, FlowRepeat } from '@prometheon/contracts';
import { useFlowGraphStore } from './flowGraphStore';
import { createSpec003ApiClient, parseSessionRoundsResponse } from './spec003ApiClient';
import { makeSession } from './testing';

const FLOW: FlowGraph = {
  id: 'flw_rep', name: 'Rep', description: '', nodes: [], edges: [],
  ui_meta: { is_template: false, template_badge: null, rounds: null, active_round_id: null, engine_class: null, config_file_path: null, turns: [] },
};

describe('setFlowRepeat', () => {
  it('writes ui_meta.repeat, removes it for once with nothing else set, and undo puts it back', () => {
    const store = useFlowGraphStore.getState();
    store.loadFlow(FLOW);
    const repeat: FlowRepeat = { mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 30, rules: [{ when: 'round >= 3', ends: 'session' }] };
    store.setFlowRepeat(repeat);
    expect(useFlowGraphStore.getState().flowUiMeta?.repeat).toEqual(repeat);
    expect(useFlowGraphStore.getState().isDirty).toBe(true);

    const onceWithLimit: FlowRepeat = { mode: { kind: 'once' }, max_tokens: 1000 };
    store.setFlowRepeat(onceWithLimit);
    expect(useFlowGraphStore.getState().flowUiMeta?.repeat).toEqual(onceWithLimit);
    const plains: (FlowRepeat | null)[] = [{ mode: { kind: 'once' }, delay_secs: 0, rules: [] }, null];
    for (const plain of plains) {
      store.setFlowRepeat(plain);
      expect(useFlowGraphStore.getState().flowUiMeta).not.toHaveProperty('repeat');
    }

    expect(store.undoGraphMutation()).toBe(true);
    expect(store.undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().flowUiMeta?.repeat).toEqual(onceWithLimit);
    expect(store.undoGraphMutation()).toBe(true);
    expect(useFlowGraphStore.getState().flowUiMeta?.repeat).toEqual(repeat);
  });
});

describe('the rounds of a session over the API', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('calls rounds, rounds/start-now and rounds/stop and parses each answer', async () => {
    const rounds = {
      rounds: [
        { number: 1, started_at_utc_ms: 10, ended_at_utc_ms: 20, ending: 'ended_by_rule', reason: 'Rejected: risky', tokens: { input_tokens: 5, output_tokens: 7 }, summary: { outputs: 2, output_bytes: 512 } },
        { number: 2, started_at_utc_ms: 30, tokens: { input_tokens: 0, output_tokens: 0 } },
      ],
      kept_rounds: 200,
    };
    const answers: unknown[] = [rounds, makeSession({ id: 'ses_now', status: 'Running' }), makeSession({ id: 'ses_stop', status: 'Stopped' })];
    const fetchMock = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(new Response(JSON.stringify(answers.shift()))));
    vi.stubGlobal('fetch', fetchMock);
    const client = createSpec003ApiClient('http://127.0.0.1:1');

    expect(await client.getSessionRounds?.('ses_1')).toEqual(rounds);
    expect((await client.startRoundNow?.('ses_1'))?.id).toBe('ses_now');
    expect((await client.stopRounds?.('ses_1', { when: 'after_round' }))?.status).toBe('Stopped');
    expect(fetchMock.mock.calls.map(([url, init]) => [url, init.method, init.body ?? null])).toEqual([
      ['http://127.0.0.1:1/api/sessions/ses_1/rounds', 'GET', null],
      ['http://127.0.0.1:1/api/sessions/ses_1/rounds/start-now', 'POST', null],
      ['http://127.0.0.1:1/api/sessions/ses_1/rounds/stop', 'POST', '{"when":"after_round"}'],
    ]);
    expect(() => parseSessionRoundsResponse({ ...rounds, rounds: [{ ...rounds.rounds[1], ending: 'gave_up' }] })).toThrow('Invalid RoundEnding for SessionRoundsResponse.rounds[0].ending');
    expect(() => parseSessionRoundsResponse({ rounds: [] })).toThrow(/kept_rounds/);
  });
});

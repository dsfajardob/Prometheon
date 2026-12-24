import { afterEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate } from '@prometheon/contracts';
import type { AttentionLists, AttentionRow } from './attentionApiClient';
import { createAttentionStore, selectAttentionCount, useAttentionStore } from './attentionStore';
import type { AttentionReader, AttentionStream } from './attentionStore';
import type { EventStreamListener } from './eventStreamClient';
import { createSpec003ApiClient } from './spec003ApiClient';
import { useSessionStore } from './sessionStore';
import { makeSession, makeTurn } from './testing/sessionFixtures';

const row = (id: string, extra: Partial<AttentionRow> = {}): AttentionRow => ({
  id, kind: 'BlockedCard', session_id: 'ses_a', session_title: 'Calculator', project_name: 'Calc',
  sentence: `Card ${id} is blocked`, action_label: 'Look', waiting_since_utc_ms: 1, ...extra,
});
const lists = (items: readonly AttentionRow[], notices: readonly AttentionRow[] = []): AttentionLists => ({ items, notices, activity: [] });
const ids = (rows: readonly AttentionRow[]): string[] => rows.map((r) => r.id);
const settle = (): Promise<void> => new Promise((resolve) => { setTimeout(resolve, 0); });

/** The global stream as the shared socket serves it: one set of listeners. */
function fakeStream(): {
  readonly stream: AttentionStream;
  readonly listeners: Set<EventStreamListener>;
  readonly state: (s: 'connected' | 'disconnected') => void;
  readonly frame: (attention: AttentionLists) => void;
} {
  const listeners = new Set<EventStreamListener>();
  return {
    listeners,
    stream: { subscribeGlobal: (l) => { listeners.add(l); return (): void => { listeners.delete(l); }; } },
    state: (s) => { for (const l of [...listeners]) l.onStateChange?.(s); },
    frame: (attention) => { for (const l of [...listeners]) l.onAttention?.({ seq: 0, ts_utc_ms: 1, attention }); },
  };
}

/** A route whose answers the test gives one by one. */
function heldRoute(): { readonly reader: AttentionReader; readonly answer: (index: number, value: AttentionLists) => void; readonly calls: () => number } {
  const answers: Array<(value: AttentionLists) => void> = [];
  const listAttention = vi.fn(() => new Promise<AttentionLists>((resolve) => { answers.push(resolve); }));
  return { reader: { listAttention }, answer: (i, value) => { answers[i]?.(value); }, calls: () => listAttention.mock.calls.length };
}

describe('useAttentionStore', () => {
  it('reads the route when the socket opens and takes all three lists from each frame, reading nothing more', async () => {
    const store = createAttentionStore();
    const { stream, state, frame } = fakeStream();
    const route = heldRoute();
    store.getState().watch(route.reader, stream);
    expect(route.calls()).toBe(0);
    state('connected');
    route.answer(0, lists([row('a')], [row('n')]));
    await settle();
    expect(store.getState()).toMatchObject({ loaded: true, activity: [] });
    expect([ids(store.getState().items), ids(store.getState().notices)]).toEqual([['a'], ['n']]);
    const activity = [{ id: 'act_1', kind: 'session_ended' as const, sentence: 'Calculator finished', session_title: 'Calculator', project_name: 'Calc', at_utc_ms: 2 }];
    frame({ items: [row('b')], notices: [], activity });
    expect([ids(store.getState().items), store.getState().notices, store.getState().activity]).toEqual([['b'], [], activity]);
    expect(route.calls()).toBe(1);
  });

  it('a frame that arrives while a read is out wins over its answer', async () => {
    const store = createAttentionStore();
    const { stream, state, frame } = fakeStream();
    const route = heldRoute();
    store.getState().watch(route.reader, stream);
    state('connected');
    frame(lists([row('new')]));
    route.answer(0, lists([row('old')]));
    await settle();
    expect(ids(store.getState().items)).toEqual(['new']);
  });

  it('of two reads that overlap, the one started last wins, whichever answers first', async () => {
    const store = createAttentionStore();
    const route = heldRoute();
    const first = store.getState().read(route.reader);
    const second = store.getState().read(route.reader);
    route.answer(1, lists([row('newer')]));
    route.answer(0, lists([row('older')]));
    expect([await first, await second]).toEqual([true, true]);
    expect(ids(store.getState().items)).toEqual(['newer']);
  });

  it('reads once again after every reconnect', async () => {
    const store = createAttentionStore();
    const { stream, state } = fakeStream();
    const route = heldRoute();
    store.getState().watch(route.reader, stream);
    state('connected');
    state('disconnected');
    state('connected');
    route.answer(1, lists([row('after')]));
    await settle();
    expect(route.calls()).toBe(2);
    expect(ids(store.getState().items)).toEqual(['after']);
  });

  it('counts its watchers: one subscription for both, the last release ends it and drops the snapshot', async () => {
    const store = createAttentionStore();
    const { stream, listeners, state, frame } = fakeStream();
    const route = heldRoute();
    const releaseA = store.getState().watch(route.reader, stream);
    const releaseB = store.getState().watch(route.reader, stream);
    expect(listeners.size).toBe(1);
    state('connected');
    expect(route.calls()).toBe(1);
    releaseA();
    releaseA();
    frame(lists([row('kept')]));
    expect(ids(store.getState().items)).toEqual(['kept']);
    // A read still out when the last watcher leaves is dropped with the snapshot.
    const late = store.getState().read(route.reader);
    releaseB();
    expect(listeners.size).toBe(0);
    route.answer(1, lists([row('late')]));
    expect(await late).toBe(true);
    expect(store.getState()).toMatchObject({ items: [], notices: [], activity: [], loaded: false });
  });

  it('without a stream reads the route once', async () => {
    const store = createAttentionStore();
    const route = heldRoute();
    store.getState().watch(route.reader, null);
    route.answer(0, lists([row('a')]));
    await settle();
    expect(route.calls()).toBe(1);
    expect(store.getState().loaded).toBe(true);
  });

  it('the count is the items, never the notices; a session gets its own items', () => {
    const store = createAttentionStore();
    store.setState({ items: [row('a'), row('b', { session_id: 'ses_b' })], notices: [row('n')], loaded: true });
    expect(selectAttentionCount(store.getState())).toBe(2);
    expect(ids(store.getState().forSession('ses_a'))).toEqual(['a']);
  });

  it('dropItem removes an answered row and blocks an older in-flight read from restoring it', async () => {
    const store = createAttentionStore();
    const route = heldRoute();
    store.setState({ items: [row('a'), row('b')], notices: [row('n1'), row('n2')], loaded: true });
    const staleRead = store.getState().read(route.reader);
    store.getState().dropItem('a');
    store.getState().dropItem('n1');
    expect([ids(store.getState().items), ids(store.getState().notices)]).toEqual([['b'], ['n2']]);
    route.answer(0, lists([row('a'), row('b')], [row('n1'), row('n2')]));
    expect(await staleRead).toBe(true);
    expect([ids(store.getState().items), ids(store.getState().notices)]).toEqual([['b'], ['n2']]);
    const freshRead = store.getState().read(route.reader);
    route.answer(1, lists([row('c')], []));
    expect(await freshRead).toBe(true);
    expect([ids(store.getState().items), ids(store.getState().notices)]).toEqual([['c'], []]);
  });
});

describe('the session store reads it', () => {
  afterEach(() => { useSessionStore.getState().reset(); });

  const GATE: OpenGate = {
    gate_id: 'gat_1', session_id: 'ses_a', kind: 'approve_output', version: 1, prompt: 'Approve the output', opened_at_utc_ms: 1,
  };

  it('loadGates is one read for the open gates and for the list', async () => {
    const listAttention = vi.fn(() => Promise.resolve(lists([row('att_gate_gat_1', { kind: 'HumanReviewGate', gate: GATE }), row('b')])));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:1'), listAttention });
    expect(await useSessionStore.getState().loadGates()).toBe(true);
    expect(useSessionStore.getState().gates).toEqual([GATE]);
    expect(ids(useAttentionStore.getState().items)).toEqual(['att_gate_gat_1', 'b']);
    expect(listAttention).toHaveBeenCalledTimes(1);
    useSessionStore.getState().reset();
    expect(useAttentionStore.getState().loaded).toBe(false);
  });

  it('resolveAttentionItem takes the item it is given and writes no answer to an agent\'s question', async () => {
    const session = makeSession({ id: 'ses_a', turns: [makeTurn({ id: 'trn_1', session_id: 'ses_a', status: 'WaitingForYou' })] });
    useSessionStore.getState().setSessions([session]);
    await useSessionStore.getState().resolveAttentionItem(row('att_question_trn_1', { kind: 'AgentQuestion', turn_id: 'trn_1' }), 'approve');
    await useSessionStore.getState().resolveAttentionItem(row('att_new', { kind: null, turn_id: 'trn_1' }), 'approve');
    expect(useSessionStore.getState().sessions).toEqual([session]);
  });
});

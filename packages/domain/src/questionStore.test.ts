import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AnswerQuestionsRequest, SessionEvent, SessionQuestionsResponse, UserQuestion } from '@prometheon/contracts';
import { createFakeQuestionApiClient, createQuestionApiClient, type QuestionApiClient } from './questionApiClient';
import {
  createQuestionStore, selectCardQuestions, selectFirstPendingQuestion, selectPendingByCard, selectPendingByTurn,
  selectPendingTotal, selectSessionQuestions, selectTurnQuestions,
} from './questionStore';
import { parseDurableEventFrame, type DurableEventFrame, type EventStreamClient, type EventStreamListener } from './eventStreamClient';

const SESSION = 'ses_1';
const q = (id: string, extra: Partial<UserQuestion> = {}): UserQuestion => ({
  id, session_id: SESSION, turn_id: 'trn_1', node_id: 'node_dev', invocation_id: 'inv_1', round_number: 1, dedup_key: `k_${id}`,
  prompt_text: `Which ${id}?`, rationale: 'It decides the layout', choices: ['Left', 'Right'], default_answer: 'Left',
  asked_at_utc_ms: Number(id.slice(-1)), ...extra,
});
const done = (question: UserQuestion): UserQuestion => (
  { ...question, answer: 'Right', answer_mode: 'choice', answered_by: 'human', answered_at_utc_ms: 50 }
);
const Q1 = q('qst_1', { card_id: 'crd_a' }), Q2 = q('qst_2', { card_id: 'crd_a' }), Q3 = q('qst_3', { card_id: 'crd_b' });
const Q4 = q('qst_4'), Q5 = q('qst_5', { turn_id: 'trn_2', card_id: null });

/** A session stream frame as the daemon sends it, read by the stream client's own parser. */
let seq = 0;
const frameOf = (event: Record<string, unknown>): DurableEventFrame => {
  seq += 1;
  return parseDurableEventFrame({
    seq, ts_utc_ms: 3, session_id: SESSION, run_id: null, turn_id: null, card_id: null, node_id: null,
    invocation_id: null, top_session_id: SESSION, payload: { stream: 'session', event },
  });
};
const asked = (question: UserQuestion): DurableEventFrame => frameOf({
  type: 'question_asked', question_id: question.id, from: { kind: 'agent', agent_id: 'agt_dev' }, to: { kind: 'user' },
  text: question.prompt_text, choices: question.choices, question,
} satisfies SessionEvent);
const answered = (question: UserQuestion): DurableEventFrame => frameOf(
  { type: 'question_answered', question_id: question.id, by: { kind: 'user' }, text: question.answer ?? '', question } satisfies SessionEvent,
);

function fakeStream(): { stream: Pick<EventStreamClient, 'openSessionStream'>; listeners: EventStreamListener[]; closed: () => number } {
  const listeners: EventStreamListener[] = [];
  let closed = 0;
  return {
    listeners,
    closed: () => closed,
    stream: {
      openSessionStream: (sessionId, listener) => {
        listeners.push(listener);
        return { sessionId, follow: () => undefined, unfollow: () => undefined, getLastSeq: () => 0, close: () => { closed += 1; } };
      },
    },
  };
}

function deferred<T>(): { readonly promise: Promise<T>; readonly resolve: (value: T) => void } {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((settle) => { resolve = settle; });
  return { promise, resolve };
}

async function watched(client: QuestionApiClient): Promise<{ store: ReturnType<typeof createQuestionStore>; push: (f: DurableEventFrame) => void }> {
  const store = createQuestionStore();
  const { stream, listeners } = fakeStream();
  store.getState().watchSession(client, stream, SESSION);
  await Promise.resolve();
  return { store, push: (frame) => { for (const l of listeners) l.onEvent?.(frame); } };
}
const ids = (questions: readonly UserQuestion[]): string[] => questions.map((question) => question.id);

afterEach(() => { vi.unstubAllGlobals(); });

describe('questionApiClient', () => {
  it('calls the five routes, takes optional fields absent or null, and refuses a bad enum or a missing field', async () => {
    const nulls = { ...q('qst_2'), card_id: null, answer: null, answer_mode: null, answered_by: null, answer_reason: null, attribution: null, answered_at_utc_ms: null, ask_more: null };
    const byAgent = { ...done(Q1), answered_by: 'orchestrator', answer_reason: 'The spec says so', attribution: { agent_id: 'agt_o', agent_name: 'Lead', harness_id: 'claude', harness_display_name: 'Claude Code' } };
    const decision = { session_id: SESSION, turn_id: 'trn_1', node_id: 'node_dev', invocation_id: 'inv_1', summary: 'Kept the API', decided_at_utc_ms: 9 };
    const answers: Record<string, unknown> = {
      'GET /api/sessions/ses_1/questions': { questions: [Q4, nulls] },
      'GET /api/sessions/ses_1/cards/crd_a/questions': { questions: [byAgent] },
      'GET /api/sessions/ses_1/decisions': { decisions: [decision, { ...decision, card_id: null, rationale: null }] },
      'POST /api/sessions/ses_1/questions/answer': { answered: [done(Q4)], pending: 2 },
      'POST /api/sessions/ses_1/cards/crd_a/questions/answer': { answered: [], pending: 2 },
      'GET /api/sessions/bad/questions': { questions: [{ ...done(Q1), answered_by: 'robot' }] },
      'GET /api/sessions/bad/decisions': { decisions: [{ ...decision, summary: undefined }] },
    };
    const fetchMock = vi.fn<typeof fetch>((input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      return Promise.resolve(new Response(JSON.stringify(answers[`${init?.method ?? 'GET'} ${new URL(url).pathname}`]), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createQuestionApiClient('http://daemon.test/');
    const request: AnswerQuestionsRequest = { answers: [{ question_id: 'qst_4', mode: 'choice', answer: 'Right' }] };

    expect((await client.listQuestions(SESSION)).questions).toEqual([Q4, nulls]);
    expect((await client.listCardQuestions(SESSION, 'crd_a')).questions).toEqual([byAgent]);
    expect((await client.listDecisions(SESSION)).decisions[1]).toEqual({ ...decision, card_id: null, rationale: null });
    expect(await client.answerQuestions(SESSION, request)).toEqual({ answered: [done(Q4)], pending: 2 });
    expect(fetchMock.mock.calls[3]?.[1]?.body).toBe(JSON.stringify(request));
    expect((await client.answerCardQuestions(SESSION, 'crd_a', { you_decide_rest: true })).pending).toBe(2);
    await expect(client.listQuestions('bad')).rejects.toThrow('answered_by');
    await expect(client.listDecisions('bad')).rejects.toThrow('summary');
  });
});

describe('questionStore', () => {
  it('adds asked questions, replaces answered ones, holds a known one once, ignores the rest, and counts what waits', async () => {
    const { store, push } = await watched(createFakeQuestionApiClient());
    for (const question of [Q1, Q2, Q3, Q4, Q5, Q1]) push(asked(question));
    push(answered(done(Q1)));
    push(asked(Q1)); // a replayed older event does not take the answer back
    push(answered(done(Q5)));
    const before = store.getState();
    for (const event of [
      { type: 'question_asked', question_id: 'qst_9', from: { kind: 'system' }, to: { kind: 'user' }, text: 'Old', choices: [] },
      { type: 'question_answered', question_id: 'qst_9', by: { kind: 'user' }, text: '', question: null },
      { type: 'question_answered', question_id: 'qst_2', by: { kind: 'user' }, text: '', question: { ...done(Q2), answer_mode: 'guess' } },
      { type: 'question_asked', question_id: 'qst_8', from: { kind: 'system' }, to: { kind: 'user' }, text: 'x', choices: [], question: q('qst_8', { session_id: 'ses_other' }) },
      { type: 'question_routed', question_id: 'qst_2', to: { kind: 'user' } },
    ]) push(frameOf(event));
    expect(store.getState()).toBe(before);

    const state = store.getState();
    expect(selectSessionQuestions(SESSION)(state)).toEqual([done(Q1), Q2, Q3, Q4, done(Q5)]);
    expect(ids(selectCardQuestions(SESSION, 'crd_a')(state))).toEqual(['qst_1', 'qst_2']);
    expect(ids(selectTurnQuestions(SESSION, 'trn_1')(state))).toEqual(['qst_4']);
    expect(selectPendingByCard(SESSION)(state)).toEqual({ crd_a: 1, crd_b: 1 });
    expect(selectPendingByTurn(SESSION)(state)).toEqual({ trn_1: 1 });
    expect(selectPendingTotal(SESSION)(state)).toBe(3);
    expect(selectFirstPendingQuestion(SESSION)(state)?.id).toBe('qst_2');
    expect(selectCardQuestions(SESSION, 'crd_a')(state)).toBe(selectCardQuestions(SESSION, 'crd_a')(store.getState()));
  });

  it('a late list answer adds what it brings but never takes back an answer a frame showed', async () => {
    const list = deferred<SessionQuestionsResponse>();
    const client: QuestionApiClient = { ...createFakeQuestionApiClient(), listQuestions: () => list.promise };
    const { store, push } = await watched(client);
    push(asked(Q1));
    push(answered(done(Q1)));
    push(asked(Q3));
    list.resolve({ questions: [Q1, Q2, done(Q3)] });
    await list.promise;
    expect(store.getState().sessions[SESSION]).toMatchObject({ questions: [done(Q1), Q2, done(Q3)], loaded: true });
  });

  const both = (request: AnswerQuestionsRequest): AnswerQuestionsRequest => ({ ...request, answers: [{ question_id: 'qst_1', mode: 'default' }, ...(request.answers ?? [])] });
  it.each([
    { name: 'an unknown question', cardId: null, request: both({ answers: [{ question_id: 'qst_7', mode: 'default' }] }), kind: 'not_found', field: null },
    { name: 'one already answered', cardId: null, request: both({ answers: [{ question_id: 'qst_5', mode: 'default' }] }), kind: 'conflict', field: null },
    { name: 'one of another card', cardId: 'crd_a', request: both({ answers: [{ question_id: 'qst_3', mode: 'default' }] }), kind: 'not_found', field: null },
    { name: 'a choice not offered', cardId: null, request: both({ answers: [{ question_id: 'qst_2', mode: 'choice', answer: 'Up' }] }), kind: 'invalid', field: 'answers[1].answer' },
    { name: 'ask more on a card', cardId: 'crd_a', request: both({ ask_more: true }), kind: 'invalid', field: 'ask_more' },
    { name: 'a secret', cardId: 'crd_a', request: both({ answers: [{ question_id: 'qst_2', mode: 'free_text', answer: 'use sk-ant-a1a1a1a1a1a1a1a1a1a1' }] }), kind: 'secret', field: 'answers[1].answer' },
  ] as const)('a refused answer keeps the daemon\'s sentence and field and writes nothing: $name', async ({ cardId, request, kind, field }) => {
    const client = createFakeQuestionApiClient({ questions: [Q1, Q2, Q3, done(Q5)] });
    const { store } = await watched(client);
    const result = cardId === null
      ? await store.getState().answerQuestions(client, SESSION, request)
      : await store.getState().answerCardQuestions(client, SESSION, cardId, request);
    expect(result).toBeNull();
    const session = store.getState().sessions[SESSION];
    expect(session?.refusal).toMatchObject({ kind, field, cardId });
    expect(session?.refusal?.detail).not.toBe('');
    expect(session?.questions).toEqual([Q1, Q2, Q3, done(Q5)]);
    expect((await client.listQuestions(SESSION)).questions).toEqual([Q1, Q2, Q3, done(Q5)]);
  });

  it('an answer applies the questions it answered and ends an earlier refusal; an ended session answers 409', async () => {
    const client = createFakeQuestionApiClient({ questions: [Q1, Q2, Q3, Q4], now: () => 50 });
    const { store } = await watched(client);
    await store.getState().answerQuestions(client, SESSION, { answers: [{ question_id: 'qst_7', mode: 'default' }] });
    const response = await store.getState().answerCardQuestions(client, SESSION, 'crd_a', {
      answers: [{ question_id: 'qst_1', mode: 'choice', answer: 'Right' }], you_decide_rest: true,
    });
    const youDecide = { ...Q2, answer_mode: 'you_decide', answered_by: 'human', answered_at_utc_ms: 50 };
    expect(response).toEqual({ answered: [done(Q1), youDecide], pending: 2 });
    expect(store.getState().sessions[SESSION]).toMatchObject({ questions: [done(Q1), youDecide, Q3, Q4], refusal: null });
    const turn = await store.getState().answerQuestions(client, SESSION, { answers: [{ question_id: 'qst_4', mode: 'free_text', answer: 'Both' }], ask_more: true });
    expect(turn?.answered[0]).toMatchObject({ answer: 'Both', ask_more: true });

    const ended = createFakeQuestionApiClient({ questions: [Q1], endedSessions: [SESSION] });
    await store.getState().answerQuestions(ended, SESSION, { you_decide_rest: true });
    expect(store.getState().sessions[SESSION]?.refusal).toMatchObject({ kind: 'conflict', field: null, cardId: null });
  });

  it('watchers share one stream; when the last leaves it is closed and nothing of the session is kept', async () => {
    const list = deferred<SessionQuestionsResponse>();
    const listQuestions = vi.fn<QuestionApiClient['listQuestions']>(() => list.promise);
    const client: QuestionApiClient = { ...createFakeQuestionApiClient(), listQuestions };
    const store = createQuestionStore();
    const { stream, listeners, closed } = fakeStream();
    const releaseBoard = store.getState().watchSession(client, stream, SESSION);
    const releaseTurn = store.getState().watchSession(client, stream, SESSION);
    expect(listeners).toHaveLength(1);
    listeners[0]?.onLagged?.(4); // what the stream missed is listed again
    expect(listQuestions).toHaveBeenCalledTimes(2);

    releaseBoard();
    releaseBoard();
    expect(closed()).toBe(0);
    expect(store.getState().sessions[SESSION]).toBeDefined();
    releaseTurn();
    expect(closed()).toBe(1);
    expect(store.getState().sessions).toEqual({});

    listeners[0]?.onEvent?.(asked(Q1));
    list.resolve({ questions: [Q2] });
    await list.promise;
    expect(store.getState().sessions).toEqual({});
  });
});

import { afterEach, describe, expect, it, vi } from 'vitest';
import type { PictureRequest } from '@prometheon/contracts';
import {
  PICTURE_NOT_SUPPORTED_MESSAGE, PICTURE_TOO_LARGE_MESSAGE, Spec002ApiError, createPictureRequestApiClient,
  createPictureRequestStore, parsePictureRequest, parsePictureRequestDetail, pendingPictureCount,
} from './index';
import type { DurableEventFrame, PictureRequestApiClient } from './index';

const FILE = { hash: 'b3', kind: 'Image', mime: 'image/png', size_bytes: 10, filename: 'logo.png', producer_node: 'n1' };
const FULFILLED = { state: 'fulfilled', file: FILE, by: 'upload', original_name: 'logo.png', at_utc_ms: 9 };

function wire(id: string, over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id, session_id: 'ses_1', turn_id: 'turn_1', run_id: 'run_1', node_id: 'n1', invocation_id: 'inv_1', agent_id: 'painter',
    try_id: `try_${id}`, name: id, prompt: 'A red logo', references: [], target_stem: `assets/${id}`,
    asked_at_utc_ms: 1, state: { state: 'pending' }, ...over,
  };
}
const req = (id: string, over: Record<string, unknown> = {}): PictureRequest => parsePictureRequest(wire(id, over));

const frame = (eventType: string, request: PictureRequest): DurableEventFrame => ({
  seq: 1, ts_utc_ms: 1, session_id: request.session_id, run_id: null, turn_id: null, card_id: null, node_id: null,
  invocation_id: null, top_session_id: null, session_path: null, stream: 'session', eventType, event: { type: eventType, request },
});

function fakeClient(list: () => Promise<PictureRequest[]>): PictureRequestApiClient {
  const never = (): Promise<never> => Promise.reject(new Error('not used'));
  return { listPictureRequests: list, getPictureRequest: never, watchedFileUrl: () => '', uploadPicture: never, pickWatchedFile: never };
}

describe('picture request parsers', () => {
  it.each([
    { name: 'pending, optional fields left out', raw: wire('a'), ok: true },
    { name: 'fulfilled with card, size, references and folder', raw: wire('a', { card_id: 'card_1', size: { width: 64, height: 64 }, references: [FILE], watch_folder: 'art', state: FULFILLED }), ok: true },
    { name: 'optional fields sent as null', raw: wire('a', { card_id: null, size: null, watch_folder: null }), ok: true },
    { name: 'an unknown state', raw: wire('a', { state: { state: 'skipped' } }), ok: false },
    { name: 'fulfilled by an unknown way', raw: wire('a', { state: { ...FULFILLED, by: 'email' } }), ok: false },
    { name: 'a reference of an unknown kind', raw: wire('a', { references: [{ ...FILE, kind: 'Svg' }] }), ok: false },
  ])('$name', ({ raw, ok }) => {
    if (ok) expect(parsePictureRequest(raw)).toEqual(Object.fromEntries(Object.entries(raw).filter(([, v]) => v !== null)));
    else expect(() => parsePictureRequest(raw)).toThrow();
  });

  it('parses the detail with its watched files', () => {
    const watched = { name: 'a.png', mime: 'image/png', size_bytes: 5, modified_at_utc_ms: 3 };
    expect(parsePictureRequestDetail({ request: wire('a'), watched_files: [watched] }).watched_files).toEqual([watched]);
  });
});

describe('picture request store', () => {
  it('keeps requests by session; frames add and update; a frame after a read started wins over its answer', async () => {
    const store = createPictureRequestStore();
    await store.getState().load(fakeClient(() => Promise.resolve([req('a', { asked_at_utc_ms: 2 })])), 'ses_1');
    store.getState().applyFrame(frame('picture_requested', req('b', { asked_at_utc_ms: 3 })));
    store.getState().applyFrame(frame('picture_requested', req('c', { session_id: 'ses_2' })));
    store.getState().applyFrame(frame('picture_fulfilled', req('a', { asked_at_utc_ms: 2, state: FULFILLED })));
    store.getState().applyFrame(frame('turn_started', req('z')));
    const ids = (sid: string): string[] => (store.getState().bySession[sid]?.requests ?? []).map((r) => `${r.id}:${r.state.state}`);
    expect(ids('ses_1')).toEqual(['a:fulfilled', 'b:pending']);
    expect(ids('ses_2')).toEqual(['c:pending']);

    let answer: (value: PictureRequest[]) => void = () => undefined;
    const reading = store.getState().load(fakeClient(() => new Promise((resolve) => { answer = resolve; })), 'ses_1');
    store.getState().applyFrame(frame('picture_fulfilled', req('b', { asked_at_utc_ms: 3, state: FULFILLED })));
    store.getState().applyFrame(frame('picture_requested', req('d', { asked_at_utc_ms: 4 })));
    answer([req('a', { asked_at_utc_ms: 2, state: FULFILLED }), req('b', { asked_at_utc_ms: 3 })]);
    await reading;
    expect(ids('ses_1')).toEqual(['a:fulfilled', 'b:fulfilled', 'd:pending']);
  });

  it('gives the pending count of a session and of a card', () => {
    const store = createPictureRequestStore();
    for (const r of [req('a', { card_id: 'card_1' }), req('b', { card_id: 'card_1', state: FULFILLED }), req('c', { card_id: 'card_2' }), req('d')]) {
      store.getState().receive(r);
    }
    const s = store.getState();
    expect([pendingPictureCount(s, 'ses_1'), pendingPictureCount(s, 'ses_1', 'card_1'), pendingPictureCount(s, 'ses_1', 'card_3'), pendingPictureCount(s, 'ses_9')])
      .toEqual([3, 1, 0, 0]);
  });
});

describe('picture upload', () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it('sends the file as the raw body with its type and the name as a query value', async () => {
    const fetchMock = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(new Response(JSON.stringify(wire('a', { state: FULFILLED })), { status: 200 })));
    vi.stubGlobal('fetch', fetchMock);
    const file = new Blob(['png'], { type: 'image/png' });
    const done = await createPictureRequestApiClient('http://127.0.0.1:9/').uploadPicture('ses_1', 'pic_1', file, 'my logo.png');
    expect(done.state.state).toBe('fulfilled');
    const [url, init] = fetchMock.mock.calls[0] ?? [];
    expect(url).toBe('http://127.0.0.1:9/api/sessions/ses_1/picture-requests/pic_1/file?name=my+logo.png');
    expect(init).toEqual({ method: 'POST', headers: { 'Content-Type': 'image/png' }, body: file });
  });

  it.each([
    { status: 413, body: 'length limit exceeded', sentence: PICTURE_TOO_LARGE_MESSAGE },
    { status: 422, body: JSON.stringify({ status: 422, detail: 'unsupported_picture', fields: [] }), sentence: PICTURE_NOT_SUPPORTED_MESSAGE },
    { status: 409, body: JSON.stringify({ status: 409, detail: 'Already handed in', fields: [] }), sentence: 'Already handed in' },
  ])('answers $status with a plain sentence', async ({ status, body, sentence }) => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(body, { status }))));
    await expect(createPictureRequestApiClient('http://127.0.0.1:9').uploadPicture('ses_1', 'pic_1', new Blob(['x']), 'x.png'))
      .rejects.toSatisfy((err: unknown) => err instanceof Spec002ApiError && err.status === status && err.detail === sentence);
  });
});

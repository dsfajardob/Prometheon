import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  ChatMessage, ChatThread, PostChatMessageResponse, SessionChatsResponse, SessionEvent,
} from '@prometheon/contracts';
import { createChatApiClient, parseChatMessage, parseSessionChatsResponse, type ChatApiClient } from './chatApiClient';
import { CHAT_REPLY_WAIT_TIMEOUT_MS, createChatStore } from './chatStore';
import { parseDurableEventFrame, type DurableEventFrame } from './eventStreamClient';

const SESSION = 'ses_1';
const DEFAULT_CHAT = 'cht_default_ses_1';
const DEFAULT_THREAD: ChatThread = { id: DEFAULT_CHAT, session_id: SESSION, title: 'Chat', is_default: true, created_at_utc_ms: 1 };
const LISTING: SessionChatsResponse = {
  chats: [DEFAULT_THREAD],
  mention_targets: [{ node_id: 'node_dev', name: 'Developer', agent_id: 'agt_dev' }],
  limits: { max_chars: 123, max_attachments: 2, max_attachment_bytes: 456 },
};

const msg = (id: string, extra: Partial<ChatMessage> = {}): ChatMessage => (
  { id, chat_id: DEFAULT_CHAT, role: 'user', content: id, attachment_ids: [], created_at_utc_ms: 2, ...extra }
);
const reply = (id: string, to: string): ChatMessage => msg(id, { role: 'orchestrator', in_reply_to: to });

/** A session stream frame as the daemon sends it, read by the stream client's own parser. */
let seq = 0;
const frameOf = (event: Record<string, unknown>): DurableEventFrame => {
  seq += 1;
  return parseDurableEventFrame({
    seq, ts_utc_ms: 3, session_id: SESSION, run_id: null, turn_id: null, card_id: null, node_id: null,
    invocation_id: null, top_session_id: SESSION, payload: { stream: 'session', event },
  });
};
const chatFrame = (message: ChatMessage): DurableEventFrame => frameOf({ type: 'chat_message', message } satisfies SessionEvent);

function deferred<T>(): { readonly promise: Promise<T>; readonly resolve: (value: T) => void } {
  let resolve: (value: T) => void = () => undefined;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

function fakeClient(post: (content: string) => Promise<PostChatMessageResponse>, stored: readonly ChatMessage[] = []): ChatApiClient {
  return {
    listChats: () => Promise.resolve(LISTING),
    createChat: () => Promise.resolve({ ...DEFAULT_THREAD, id: 'cht_2', is_default: false, title: 'Chat 2' }),
    listMessages: () => Promise.resolve({ messages: [...stored] }),
    postMessage: (_chatId, request) => post(request.content),
  };
}

const answer = (message: ChatMessage, dispatched: boolean): PostChatMessageResponse => (
  { message, route: { kind: 'default_responder' }, dispatched }
);

async function openStore(client: ChatApiClient): Promise<ReturnType<typeof createChatStore>> {
  const store = createChatStore();
  await store.getState().openSession(client, SESSION);
  await store.getState().loadMessages(client, DEFAULT_CHAT);
  return store;
}

const idsOf = (store: ReturnType<typeof createChatStore>): string[] =>
  (store.getState().threads[DEFAULT_CHAT]?.messages ?? []).map((m) => m.id);

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('chatApiClient', () => {
  it('calls the four chat routes and refuses a malformed answer', async () => {
    const answers: Record<string, unknown> = {
      'GET /api/sessions/ses_1/chats': LISTING,
      'POST /api/sessions/ses_1/chats': { ...DEFAULT_THREAD, id: 'cht_2', is_default: false },
      'GET /api/chats/cht_2/messages': { messages: [reply('cmg_2', 'cmg_1')] },
      'POST /api/chats/cht_2/messages': { message: msg('cmg_3'), route: { kind: 'direct_consult', node_id: 'n', agent_id: 'a', question: 'q' }, dispatched: true },
      'GET /api/chats/bad/messages': { messages: [{ ...msg('cmg_4'), role: 'robot' }] },
      'POST /api/chats/bad/messages': { message: msg('cmg_5'), route: { kind: 'nobody' }, dispatched: false },
    };
    const fetchMock = vi.fn<typeof fetch>((input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
      const key = `${init?.method ?? 'GET'} ${new URL(url).pathname}`;
      return Promise.resolve(new Response(JSON.stringify(answers[key]), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    const client = createChatApiClient('http://daemon.test/');

    expect(await client.listChats(SESSION)).toEqual(LISTING);
    expect((await client.createChat(SESSION, { title: 'Plan' })).id).toBe('cht_2');
    expect(fetchMock.mock.calls[1]?.[1]?.body).toBe(JSON.stringify({ title: 'Plan' }));
    expect((await client.listMessages('cht_2')).messages).toEqual([reply('cmg_2', 'cmg_1')]);
    expect((await client.postMessage('cht_2', { content: '@n q' })).route).toEqual({ kind: 'direct_consult', node_id: 'n', agent_id: 'a', question: 'q' });
    await expect(client.listMessages('bad')).rejects.toThrow('role');
    await expect(client.postMessage('bad', { content: 'x' })).rejects.toThrow('route');
  });

  it('carries who wrote a message and who answers the session; a missing or malformed one reads as absent', () => {
    const noModel = { agent_id: 'agt_chat', agent_name: 'Planner', harness_id: 'fake_cli', harness_display_name: 'Fake CLI' };
    const who = { ...noModel, model_id: 'fast-1' };
    expect(parseChatMessage({ ...reply('cmg_1', 'cmg_0'), attribution: who }).attribution).toEqual(who);
    expect(parseChatMessage({ ...reply('cmg_1', 'cmg_0'), attribution: { ...who, model_id: null } }).attribution).toEqual(noModel);
    expect(parseSessionChatsResponse({ ...LISTING, responder: who }).responder).toEqual(who);
    // As an older daemon answers, and as a broken value: exactly what it was before, no throw.
    expect(parseChatMessage(reply('cmg_1', 'cmg_0'))).toEqual(reply('cmg_1', 'cmg_0'));
    expect(parseSessionChatsResponse(LISTING)).toEqual(LISTING);
    for (const broken of [null, 'Planner', [who], { ...who, agent_name: 7 }, { ...who, model_id: 3 }, { agent_id: 'agt_chat' }]) {
      expect(parseChatMessage({ ...reply('cmg_1', 'cmg_0'), attribution: broken })).toEqual(reply('cmg_1', 'cmg_0'));
      expect(parseSessionChatsResponse({ ...LISTING, responder: broken })).toEqual(LISTING);
    }
  });
});

describe('chatStore', () => {
  it('keeps the virtual default thread and the listing as received, and forgets them on close', async () => {
    const store = await openStore(fakeClient(() => Promise.reject(new Error('unused'))));
    const session = store.getState().sessions[SESSION];
    expect(session).toEqual({ listing: LISTING, loading: false, error: null });
    expect(store.getState().threads).toEqual({ [DEFAULT_CHAT]: { sessionId: SESSION, messages: [], loaded: true, awaitingReply: [] } });

    store.getState().closeSession(SESSION);
    store.getState().applyFrame(chatFrame(msg('cmg_late')));
    expect(store.getState().sessions).toEqual({});
    expect(store.getState().threads).toEqual({});
  });

  it.each([
    { order: 'POST answer first', eventFirst: false },
    { order: 'live event first', eventFirst: true },
  ])('merges the POST answer and the live event by id ($order)', async ({ eventFirst }) => {
    const post = deferred<PostChatMessageResponse>();
    const store = await openStore(fakeClient(() => post.promise, [msg('cmg_0')]));
    store.getState().applyFrame(chatFrame(msg('cmg_live')));
    const sending = store.getState().sendMessage(fakeClient(() => post.promise), DEFAULT_CHAT, { content: 'hi' });
    if (eventFirst) store.getState().applyFrame(chatFrame(msg('cmg_1')));
    post.resolve(answer(msg('cmg_1'), false));
    await sending;
    store.getState().applyFrame(chatFrame(msg('cmg_1')));
    store.getState().applyFrame(chatFrame(reply('cmg_2', 'cmg_1')));
    expect(idsOf(store)).toEqual(['cmg_0', 'cmg_live', 'cmg_1', 'cmg_2']);

    // A later listing keeps the stored order and what it does not hold yet after it.
    await store.getState().loadMessages(fakeClient(() => post.promise, [msg('cmg_0'), msg('cmg_1'), msg('cmg_live')]), DEFAULT_CHAT);
    expect(idsOf(store)).toEqual(['cmg_0', 'cmg_1', 'cmg_live', 'cmg_2']);
  });

  it.each([
    { name: 'not dispatched never waits', dispatched: false, replyFirst: false, before: false, after: false },
    { name: 'dispatched waits until its reply', dispatched: true, replyFirst: false, before: true, after: false },
    { name: 'a reply before the POST answer leaves nothing waiting', dispatched: true, replyFirst: true, before: false, after: false },
  ])('waiting for a reply: $name', async ({ dispatched, replyFirst, before, after }) => {
    const post = deferred<PostChatMessageResponse>();
    const client = fakeClient(() => post.promise);
    const store = await openStore(client);
    const sending = store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'hi' });
    if (replyFirst) {
      store.getState().applyFrame(chatFrame(msg('cmg_1')));
      store.getState().applyFrame(chatFrame(reply('cmg_r', 'cmg_1')));
    }
    post.resolve(answer(msg('cmg_1'), dispatched));
    await sending;
    const waiting = (): boolean => store.getState().threads[DEFAULT_CHAT]?.awaitingReply.includes('cmg_1') ?? false;
    expect(waiting()).toBe(before);
    store.getState().applyFrame(chatFrame(reply('cmg_other', 'cmg_0')));
    expect(waiting()).toBe(before);
    store.getState().applyFrame(chatFrame(reply('cmg_r', 'cmg_1')));
    expect(waiting()).toBe(after);
  });

  it('keeps waiting across mid-reply command System notes until the reply or a terminal failure note arrives', async () => {
    let count = 0;
    const client = fakeClient(() => {
      count += 1;
      return Promise.resolve(answer(msg(`cmg_${String(count)}`), true));
    });
    const store = await openStore(client);
    const waiting = (id: string): boolean => store.getState().threads[DEFAULT_CHAT]?.awaitingReply.includes(id) ?? false;

    await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'add two cards' });
    expect(waiting('cmg_1')).toBe(true);

    for (const [id, content] of [
      ['cmg_n1', 'Added card C-1 to the Backlog from the chat: Write tests'],
      ['cmg_n1d', 'Added draft card C-1 to the Backlog from the chat (accept it on the Board to run): Write tests'],
      ['cmg_n1s', 'Added 1 draft card from Zebra to the Backlog (accept it on the Board to run): C-2.'],
      ['cmg_n1a', 'Asked Zebra for more cards; they will arrive in the Backlog when ready.'],
      ['cmg_n2', 'Returned card C-2 to the Backlog from the chat.'],
      ['cmg_n2r', 'Asked to return running card C-2 to the Backlog from the chat — confirm on the Board before stopping its work.'],
      ['cmg_n3', 'Moved card C-3 to the Backlog from the chat.'],
      ['cmg_n4', 'Paused the session from the chat. Work already started finishes first.'],
      ['cmg_n5', 'This reply cannot use its commands, so it answers in words only and changes nothing.'],
    ] as const) {
      store.getState().applyFrame(chatFrame(msg(id, { role: 'system', in_reply_to: 'cmg_1', invocation_id: 'inv_1', content })));
      expect(waiting('cmg_1'), content).toBe(true);
    }

    store.getState().applyFrame(chatFrame(reply('cmg_r1', 'cmg_1')));
    expect(waiting('cmg_1')).toBe(false);

    // Terminal failure / stopped System notes (with or without invocation_id) DO end the wait.
    for (const [noteId, content, invocationId] of [
      ['cmg_fail', 'Orchestrator could not answer: its run failed. Its run holds the details.', 'inv_2'],
      ['cmg_cut', 'The reply was stopped before it was finished.', 'inv_3'],
      ['cmg_paused', 'The session is paused, so nobody answers in its chat. Resume is in the session\'s controls, at the top of the session.', undefined],
    ] as const) {
      const sent = await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'status?' });
      const sentId = sent?.message.id ?? '';
      expect(waiting(sentId)).toBe(true);
      store.getState().applyFrame(chatFrame(msg(noteId, {
        role: 'system',
        in_reply_to: sentId,
        ...(invocationId !== undefined ? { invocation_id: invocationId } : {}),
        content,
      })));
      expect(waiting(sentId), content).toBe(false);
    }
  });

  it('clears earlier waiting messages when a reply answers a newer user message, or after the 305s safety timeout', async () => {
    vi.useFakeTimers();
    let count = 0;
    const client = fakeClient(() => {
      count += 1;
      return Promise.resolve(answer(msg(`cmg_${String(count)}`, { seq: count }), true));
    });
    const store = await openStore(client);
    const waiting = (): readonly string[] => store.getState().threads[DEFAULT_CHAT]?.awaitingReply ?? [];

    await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'one' });
    await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'two' });
    await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'three' });
    expect(waiting()).toEqual(['cmg_1', 'cmg_2', 'cmg_3']);

    // Follow-up reply answers cmg_2 (superseding cmg_1), while cmg_3 (sent later) stays waiting.
    store.getState().applyFrame(chatFrame(msg('cmg_r2', { role: 'agent', agent_node_id: 'node_dev', in_reply_to: 'cmg_2', seq: 4 })));
    expect(waiting()).toEqual(['cmg_3']);

    // If no reply or note ever arrives for cmg_3, the 305_000 ms safety timeout clears it cleanly.
    vi.advanceTimersByTime(CHAT_REPLY_WAIT_TIMEOUT_MS - 1);
    expect(waiting()).toEqual(['cmg_3']);
    vi.advanceTimersByTime(1);
    expect(waiting()).toEqual([]);
  });

  it('shows messages in the store\'s order when they carry it, whatever order they arrive in', async () => {
    const post = deferred<PostChatMessageResponse>();
    const client = fakeClient(() => post.promise, [msg('cmg_0', { seq: 1 })]);
    const store = await openStore(client);
    const sending = store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'hi' });
    // Another writer's message is stored after this one and announced before its POST answers.
    store.getState().applyFrame(chatFrame(msg('cmg_other', { seq: 3 })));
    post.resolve(answer(msg('cmg_1', { seq: 2 }), false));
    await sending;
    expect(idsOf(store)).toEqual(['cmg_0', 'cmg_1', 'cmg_other']);
    // Parsed from the wire as the daemon sends it.
    const parsed = parseChatMessage(JSON.parse(JSON.stringify(msg('cmg_9', { seq: 9 }))));
    expect(parsed.seq).toBe(9);
  });

  it('marks only the lagged session\'s threads unread, and a new read brings what the stream missed', async () => {
    const client = fakeClient(() => Promise.resolve(answer(msg('cmg_1'), true)), [msg('cmg_1'), reply('cmg_r', 'cmg_1')]);
    const store = createChatStore();
    await store.getState().openSession(client, SESSION);
    await store.getState().sendMessage(client, DEFAULT_CHAT, { content: 'hi' });
    store.setState((state) => ({ threads: { ...state.threads, cht_other: { sessionId: 'ses_2', messages: [], loaded: true, awaitingReply: [] } } }));

    store.getState().markStale(SESSION);
    expect(store.getState().threads[DEFAULT_CHAT]).toMatchObject({ loaded: false, awaitingReply: ['cmg_1'] });
    expect(idsOf(store)).toEqual(['cmg_1']);
    expect(store.getState().threads['cht_other']?.loaded).toBe(true);
    await store.getState().loadMessages(client, DEFAULT_CHAT);
    expect(store.getState().threads[DEFAULT_CHAT]).toMatchObject({ loaded: true, awaitingReply: [] });
    expect(idsOf(store)).toEqual(['cmg_1', 'cmg_r']);
  });

  it('drops a malformed frame and keeps taking the stream', async () => {
    const store = await openStore(fakeClient(() => Promise.reject(new Error('unused'))));
    const before = store.getState();
    for (const event of [
      { type: 'chat_message', message: { ...msg('cmg_bad'), attachment_ids: 'none' } },
      { type: 'chat_message' },
      { type: 'chat_message', message: msg('cmg_x', { chat_id: 'cht_unknown' }) },
      { type: 'card_updated', card_id: 'crd_1', changed_fields: [] },
    ]) store.getState().applyFrame(frameOf(event));
    expect(store.getState()).toBe(before);
    store.getState().applyFrame(chatFrame(msg('cmg_ok')));
    expect(idsOf(store)).toEqual(['cmg_ok']);
  });
});

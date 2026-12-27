import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentAttribution, ArtifactRecord, ChatMessage, ChatThread, HarnessOverview, InvocationRecord, PostChatMessageRequest, PostChatMessageResponse,
  SessionChatsResponse, SessionViewTab,
} from '@prometheon/contracts';
import {
  COORDINATOR_NODE_ID, KEYBOARD_PREFS_STORAGE_KEY, createSpec003ApiClient, createStarterAgents, useAgentRosterStore, useChatStore, useNavigationStore, useSessionStore,
} from '@prometheon/domain';
import type { ArtifactsApiClient, ChatApiClient, DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions, makeSession, makeTurn } from '@prometheon/domain/testing';
import { setLocale } from '@prometheon/ui';
import { SessionChatDrawer, SessionChatToggle } from './SessionChatDrawer';
import type { ChatDrafts } from './SessionChatDrawer';
import { SessionWorkspace } from './SessionWorkspace';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const SESSION_ID = 'ses_chat';
const DEFAULT_ID = 'cht_default_ses_chat';
const LISTING: SessionChatsResponse = {
  chats: [{ id: DEFAULT_ID, session_id: SESSION_ID, title: 'Session chat', is_default: true, created_at_utc_ms: 1 }],
  mention_targets: [
    { node_id: 'agent-dev', name: 'Developer', agent_id: 'agt_dev' },
    { node_id: 'designer', name: 'Designer', agent_id: 'agt_des' },
    { node_id: 'agent-qa', name: 'Tester', agent_id: 'agt_qa' },
  ],
  // Smaller than the daemon's own numbers: the drawer must read them from the listing.
  limits: { max_chars: 40, max_attachments: 2, max_attachment_bytes: 1024 },
};

function message(id: string, overrides: Partial<ChatMessage> = {}): ChatMessage {
  return { id, chat_id: DEFAULT_ID, role: 'user', content: 'hello there', attachment_ids: [], created_at_utc_ms: 1_765_000_000_000, ...overrides };
}

function fakeClient(answer: (request: PostChatMessageRequest) => PostChatMessageResponse, stored: readonly ChatMessage[][] = [], listing: SessionChatsResponse = LISTING) {
  let lists = 0;
  let threads: ChatThread[] = listing.chats;
  return {
    listChats: vi.fn(() => Promise.resolve({ ...listing, chats: threads })),
    createChat: vi.fn((sessionId: string) => {
      const created: ChatThread = { id: 'cht_second', session_id: sessionId, title: 'Chat 2', is_default: false, created_at_utc_ms: 2 };
      threads = [...threads, created];
      return Promise.resolve(created);
    }),
    listMessages: vi.fn(() => { lists += 1; return Promise.resolve({ messages: stored[lists - 1] ?? [] }); }),
    postMessage: vi.fn((_chatId: string, request: PostChatMessageRequest) => Promise.resolve(answer(request))),
  } satisfies ChatApiClient;
}

/** As the daemon answers: the message as stored, its files as attachment ids. */
const notDispatched = (request: PostChatMessageRequest): PostChatMessageResponse => ({
  message: message('cmg_sent', { content: request.content, attachment_ids: (request.attachments ?? []).map((_, i) => `art_${String(i)}`) }),
  route: { kind: 'default_responder' },
  dispatched: false,
});

function artifact(id: string, name: string): ArtifactRecord {
  return {
    id, session_id: SESSION_ID, turn_id: '', chat_id: DEFAULT_ID, producer: 'user', iteration: 0, name, relative_path: name,
    type: 'attachment', mime: name.endsWith('.png') ? 'image/png' : 'text/plain', blake3_hash: 'h', size_bytes: 1, created_at_utc_ms: 1,
  };
}

/** The content store as the daemon lists it: attachments of the default thread by their names. */
function fakeArtifacts(names: Readonly<Record<string, string>>): ArtifactsApiClient {
  return {
    listArtifacts: () => Promise.resolve(Object.entries(names).map(([id, name]) => artifact(id, name))),
    contentUrl: (id) => `http://daemon.test/api/artifacts/${id}/content`,
    loadText: () => Promise.resolve(''),
  };
}

interface FakeStream {
  readonly client: EventStreamClient;
  readonly isOpen: () => boolean;
  readonly emit: (m: ChatMessage) => void;
  /** The daemon closed the socket for lagging; the client is back at the tail. */
  readonly lagAndReconnect: () => void;
}

function fakeStream(): FakeStream {
  let listener: EventStreamListener | null = null;
  let seq = 0;
  const client: EventStreamClient = {
    openSessionStream: (sessionId, opened) => {
      listener = opened;
      return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: () => { if (listener === opened) listener = null; } };
    },
    follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
    getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
  };
  const emit = (m: ChatMessage): void => {
    seq += 1;
    const frame: DurableEventFrame = {
      seq, ts_utc_ms: seq, session_id: SESSION_ID, run_id: null, turn_id: null, card_id: null, node_id: null, invocation_id: null,
      top_session_id: null, session_path: null, stream: 'session', eventType: 'chat_message', event: { type: 'chat_message', message: m },
    };
    act(() => { listener?.onEvent?.(frame); });
  };
  const lagAndReconnect = (): void => {
    act(() => {
      listener?.onLagged?.(seq);
      listener?.onStateChange?.('disconnected');
      listener?.onStateChange?.('connecting');
      listener?.onStateChange?.('connected');
    });
  };
  return { client, isOpen: () => listener !== null, emit, lagAndReconnect };
}

async function renderDrawer(client: ChatApiClient, stream: EventStreamClient | null = null) {
  const onClose = vi.fn();
  const view = render(<div style={{ width: 1440, height: 900 }}><SessionChatDrawer sessionId={SESSION_ID} client={client} streamClient={stream} onClose={onClose} /></div>);
  await screen.findByTestId('chat-new-thread');
  return { ...view, onClose };
}

function composer(): HTMLTextAreaElement {
  const box = screen.getByTestId('chat-composer');
  if (!(box instanceof HTMLTextAreaElement)) throw new Error('the composer is a textarea');
  return box;
}

function type(text: string): HTMLTextAreaElement {
  const box = composer();
  fireEvent.change(box, { target: { value: text, selectionStart: text.length, selectionEnd: text.length } });
  return box;
}

function selectedThread(): string {
  const select = screen.getByTestId('chat-thread-switcher');
  return select instanceof HTMLSelectElement ? select.value : '';
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useChatStore.setState({ sessions: {}, threads: {} });
  useSessionStore.setState({ artifactsClient: null });
  useAgentRosterStore.setState({ agents: [], harnesses: [] });
  useNavigationStore.getState().resetNavigation();
});

/** A CLI of this computer as the roster has it, with one model of its own. */
function fakeHarness(): HarnessOverview {
  const base = makeHarnessOverviewsFromDefinitions()[0];
  if (base === undefined) throw new Error('a harness ships');
  return { ...base, descriptor: { ...base.descriptor, harness_id: 'fake_cli', display_name: 'Fake CLI', models: [{ id: 'fast-1', label: 'Fast One', efforts: [] }] } };
}

const PLANNER: AgentAttribution = { agent_id: 'agt_chat', agent_name: 'Planner', harness_id: 'fake_cli', harness_display_name: 'Fake CLI', model_id: 'fast-1' };

describe('Session chat drawer (1440x900)', () => {
  it('opens on the default thread at 384px with the composer focused, and starts another thread by its button only', async () => {
    const client = fakeClient(notDispatched);
    const { container } = await renderDrawer(client);
    expect(screen.getByTestId('session-chat-drawer').style.width).toBe('384px');
    expect(document.activeElement).toBe(composer());
    expect(await screen.findByText('No messages yet.')).toBeTruthy();
    expect(screen.getByRole('log', { name: 'Messages' })).toBeTruthy();
    // One thread: nothing to switch to, and the header says "Chat" once.
    expect(screen.queryByTestId('chat-thread-switcher')).toBeNull();
    expect(screen.getByTestId('session-chat-drawer').querySelector('header')?.textContent).toBe('Chat');
    // A listing without who answers (an older daemon, nobody set) adds no line.
    expect(screen.queryByTestId('chat-responder')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'New chat' }));
    await waitFor(() => { expect(selectedThread()).toBe('cht_second'); });
    expect(client.createChat).toHaveBeenCalledWith(SESSION_ID, {});
    const switcher = screen.getByTestId('chat-thread-switcher');
    // 4px taller than the buttons: its margins keep the header at one height.
    expect(switcher.parentElement?.className).toContain('-my-0.5');
    expect(within(switcher).getAllByRole('option').map((o) => o.textContent)).toEqual(['Main', 'Chat 2']);
    // Moving through the list only switches threads: it never stores one.
    fireEvent.change(switcher, { target: { value: DEFAULT_ID } });
    fireEvent.change(switcher, { target: { value: 'cht_second' } });
    expect(selectedThread()).toBe('cht_second');
    expect(client.createChat).toHaveBeenCalledTimes(1);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('refuses a secret in place, and shows the daemon\'s own sentence when it refuses', async () => {
    const refusal = "Field 'content' contains forbidden secret/API-key pattern (sk-*)";
    let failure: Error = Object.assign(new Error(refusal), { status: 422 });
    const client = fakeClient(() => { throw failure; });
    await renderDrawer(client);
    expect(screen.queryByTestId('chat-composer-notice')).toBeNull();
    fireEvent.keyDown(type('use sk-live-a1a1a1a1a1a1a1a1a1a1a1a1'), { key: 'Enter' });
    // Whole: it wraps (three lines at most) and its title holds the sentence, never cut on one line.
    const sentence = 'This looks like a key or a password: a message cannot hold one.';
    const notice = screen.getByTestId('chat-composer-notice');
    expect([notice.textContent, notice.title, notice.getAttribute('role')]).toEqual([sentence, sentence, 'alert']);
    expect(notice.className).toContain('line-clamp-3');
    expect(notice.className).not.toContain('truncate');
    // Laid over the feed (nothing moves) in the warning tone, apart from the grey status line.
    expect(notice.className.split(' ')).toEqual(expect.arrayContaining(['absolute', 'bottom-full', 'text-status-warning']));
    expect(client.postMessage).not.toHaveBeenCalled();
    fireEvent.keyDown(type('the daemon knows more shapes'), { key: 'Enter' });
    // A field outside the chat keeps the focus the person gave it while the message was on its way.
    const outside = document.body.appendChild(document.createElement('input'));
    outside.focus();
    await waitFor(() => { expect(screen.getByTestId('chat-composer-notice').textContent).toBe(refusal); });
    expect(composer().value).toBe('the daemon knows more shapes');
    expect(document.activeElement).toBe(outside);
    outside.remove();
    // Not a refusal: the browser's own words are not shown. The focus that fell to the page comes back.
    failure = new TypeError('Failed to fetch');
    fireEvent.keyDown(type('the daemon is gone'), { key: 'Enter' });
    expect(document.activeElement).toBe(document.body);
    await waitFor(() => { expect(screen.getByTestId('chat-composer-notice').textContent).toBe('The message could not be sent.'); });
    expect(document.activeElement).toBe(composer());
  });

  it('counts characters as the daemon does and refuses what is over the listed limits', async () => {
    const client = fakeClient(notDispatched);
    useSessionStore.setState({ artifactsClient: fakeArtifacts({ art_0: 'shot.png', art_1: 'a.txt' }) });
    await renderDrawer(client);
    type('a'.repeat(35));
    expect(screen.queryByTestId('chat-char-count')).toBeNull();
    type('😀'.repeat(37));
    const counter = screen.getByTestId('chat-char-count');
    expect(counter.textContent).toBe('37 / 40');
    expect(counter.className).toContain('tabular-nums');
    fireEvent.keyDown(type('a'.repeat(41)), { key: 'Enter' });
    expect(screen.getByTestId('chat-composer-notice').textContent).toBe('A message can hold at most 40 characters.');
    fireEvent.keyDown(type('line one'), { key: 'Enter', shiftKey: true });
    expect(client.postMessage).not.toHaveBeenCalled();

    type('see the files');
    const input = screen.getByTestId('chat-file-input');
    const file = (name: string, mime: string = 'text/plain'): File => new File(['x'], name, { type: mime });
    // A pasted screenshot takes the path of a chosen file.
    fireEvent.paste(composer(), { clipboardData: { items: [{ kind: 'file', getAsFile: () => file('shot.png', 'image/png') }] } });
    expect(screen.getByTestId('chat-file-count').textContent).toBe('1 / 2 files');
    fireEvent.change(input, { target: { files: [file('a.txt'), file('b.txt')] } });
    fireEvent.click(screen.getByTestId('chat-send'));
    expect(screen.getByTestId('chat-composer-notice').textContent).toBe('At most 2 files can go with one message.');
    expect(client.postMessage).not.toHaveBeenCalled();

    fireEvent.click(screen.getByLabelText('Remove b.txt'));
    fireEvent.click(screen.getByLabelText('Remove a.txt'));
    fireEvent.change(input, { target: { files: [new File(['x'.repeat(1025)], 'big.bin')] } });
    fireEvent.click(screen.getByTestId('chat-send'));
    expect(screen.getByTestId('chat-composer-notice').textContent).toMatch(/^big\.bin is larger than .+ MiB\.$/);
    fireEvent.click(screen.getByLabelText('Remove big.bin'));
    expect(screen.queryByTestId('chat-composer-notice')).toBeNull();
    fireEvent.change(input, { target: { files: [file('a.txt')] } });
    fireEvent.click(screen.getByTestId('chat-send'));
    await waitFor(() => { expect(client.postMessage).toHaveBeenCalledTimes(1); });
    const sent = client.postMessage.mock.calls[0]?.[1];
    expect(sent?.content).toBe('see the files');
    expect(sent?.attachments?.map((a) => [a.name, a.kind, a.path.startsWith('data:')])).toEqual([['shot.png', 'Image', true], ['a.txt', 'Text', true]]);
    // The stored message names its files as the content store lists them, each a link to its bytes;
    // a picture shows as its thumbnail (browser check 10).
    const links = await within(await screen.findByTestId('chat-message-cmg_sent')).findAllByRole('link');
    expect(links.map((a) => [a.textContent, a.getAttribute('href')])).toEqual([
      ['', 'http://daemon.test/api/artifacts/art_0/content'], ['a.txt', 'http://daemon.test/api/artifacts/art_1/content'],
    ]);
    expect(screen.getByTestId('chat-picture-art_0').getAttribute('src')).toBe('http://daemon.test/api/artifacts/art_0/content');
    expect(screen.getByTestId('chat-picture-art_0').getAttribute('alt')).toBe('shot.png');
    expect(links[0]?.title).toBe('shot.png');
    expect(links[0]?.className).toContain('focus-visible:ring-2');
  });

  it('completes a leading @mention by keyboard; Escape closes the list first and the drawer second', async () => {
    const client = fakeClient(notDispatched);
    const { onClose } = await renderDrawer(client);
    const box = type('@de');
    const options = within(screen.getByTestId('chat-mention-list')).getAllByRole('option');
    expect(options.map((o) => o.textContent)).toEqual(['Developeragent-dev', 'Designerdesigner']);
    fireEvent.keyDown(box, { key: 'ArrowDown' });
    expect(options[1]?.getAttribute('aria-selected')).toBe('true');
    fireEvent.keyDown(box, { key: 'Enter' });
    expect(box.value).toBe('@Designer ');
    expect(screen.queryByTestId('chat-mention-list')).toBeNull();
    fireEvent.keyDown(type('@agent-q'), { key: 'Tab' });
    expect(box.value).toBe('@Tester ');
    type('ask @de');
    expect(screen.queryByTestId('chat-mention-list')).toBeNull();
    expect(client.postMessage).not.toHaveBeenCalled();

    type('@t');
    fireEvent.keyDown(box, { key: 'Escape' });
    expect(screen.queryByTestId('chat-mention-list')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(box, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('shows a message once when the answer and the live event both bring it, and tells the four roles apart', async () => {
    const stream = fakeStream();
    const client = fakeClient(() => ({ message: message('cmg_1'), route: { kind: 'default_responder' }, dispatched: true }));
    const { unmount } = await renderDrawer(client, stream.client);
    await waitFor(() => { expect(client.listMessages).toHaveBeenCalled(); });
    fireEvent.keyDown(type('hello there'), { key: 'Enter' });
    await screen.findByTestId('chat-message-cmg_1');
    expect(composer().value).toBe('');
    expect(screen.getByTestId('chat-reply-state').textContent).toBe('Waiting for a reply…');

    stream.emit(message('cmg_1'));
    expect(screen.getAllByText('hello there')).toHaveLength(1);
    // A mid-reply command System note leaves "Waiting for a reply…" visible until the reply arrives.
    stream.emit(message('cmg_cmd', { role: 'system', content: 'Added card C-1 to the Backlog from the chat: Fix bug', in_reply_to: 'cmg_1', invocation_id: 'inv_1' }));
    expect(screen.getByTestId('chat-reply-state').textContent).toBe('Waiting for a reply…');
    stream.emit(message('cmg_2', { role: 'agent', agent_node_id: 'agent-dev', content: 'On it.', in_reply_to: 'cmg_1' }));
    stream.emit(message('cmg_3', { role: 'orchestrator', content: 'Noted.' }));
    stream.emit(message('cmg_4', { role: 'system', content: 'Paused session' }));
    stream.emit(message('cmg_5', { role: 'orchestrator', content: 'Done.' }));
    // Only the first orchestrator message explains the word; its repeat stays plain.
    expect(within(screen.getByTestId('chat-message-cmg_3')).getByTestId('term-hint-orchestrator').textContent).toBe('Orchestrator');
    expect(screen.getAllByTestId('term-hint-orchestrator')).toHaveLength(1);
    const items = ['cmg_1', 'cmg_cmd', 'cmg_2', 'cmg_3', 'cmg_4'].map((id) => screen.getByTestId(`chat-message-${id}`));
    expect(items.map((el) => el.getAttribute('data-role'))).toEqual(['user', 'system', 'agent', 'orchestrator', 'system']);
    expect(items.map((el) => el.textContent?.split(/\d/)[0])).toEqual(['You', 'Note Added card C-', 'Developer', 'Orchestrator', 'Note Paused session']);
    expect(new Set(['cmg_1', 'cmg_2', 'cmg_3', 'cmg_4'].map((id) => screen.getByTestId(`chat-message-${id}`).className)).size).toBe(4);
    expect(items[2]?.className.split(' ')).toContain('border-l');
    expect(items[0]?.querySelector('time')?.className).toContain('tabular-nums');
    // Messages stored without an attribution read exactly as before.
    expect(screen.queryAllByTestId(/^chat-attribution-/)).toHaveLength(0);
    expect(screen.queryByTestId('chat-reply-state')).toBeNull();
    // A keystroke draws the composer again, not every message.
    const clock = vi.spyOn(Date.prototype, 'toLocaleTimeString');
    type('one more');
    expect(clock).not.toHaveBeenCalled();

    unmount();
    expect(stream.isOpen()).toBe(false);
    expect(useChatStore.getState().sessions[SESSION_ID]).toBeUndefined();
  });

  it('reads the thread again after the stream lagged: the missed reply shows and the wait ends', async () => {
    const stream = fakeStream();
    const sent = message('cmg_1');
    const missed = message('cmg_2', { role: 'orchestrator', content: 'Missed while lagging.', in_reply_to: 'cmg_1' });
    const client = fakeClient(() => ({ message: sent, route: { kind: 'default_responder' }, dispatched: true }), [[], [sent, missed]]);
    await renderDrawer(client, stream.client);
    await waitFor(() => { expect(client.listMessages).toHaveBeenCalledTimes(1); });
    fireEvent.keyDown(type('hello there'), { key: 'Enter' });
    expect((await screen.findByTestId('chat-reply-state')).textContent).toBe('Waiting for a reply…');

    stream.lagAndReconnect();
    await screen.findByTestId('chat-message-cmg_2');
    expect(client.listChats).toHaveBeenCalledTimes(2);
    expect(client.listMessages).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('chat-reply-state')).toBeNull();
    expect(screen.queryByText('Loading the conversation…')).toBeNull();
  });

  it('says once in plain words that nobody will reply, and lets the note answer an unknown mention', async () => {
    const note = message('cmg_note', { role: 'system', content: 'Nobody here is called Ana. You can ask Developer, Designer, Tester.', in_reply_to: 'cmg_sent' });
    let route: PostChatMessageResponse['route'] = { kind: 'default_responder' };
    const client = fakeClient((request) => ({ ...notDispatched(request), route }), [[], [message('cmg_sent'), note]]);
    await renderDrawer(client);
    fireEvent.keyDown(type('anyone?'), { key: 'Enter' });
    expect((await screen.findByTestId('chat-reply-state')).textContent).toBe('No one is set to reply in this session yet.');
    expect(screen.queryByText('Waiting for a reply…')).toBeNull();

    // The status line steps aside while a notice lies over its place: the two never overlap.
    expect(screen.getByTestId('chat-reply-state').className).not.toContain('invisible');
    fireEvent.keyDown(type('a'.repeat(41)), { key: 'Enter' });
    expect(screen.getByTestId('chat-composer-notice').textContent).toBe('A message can hold at most 40 characters.');
    expect(screen.getByTestId('chat-reply-state').className).toContain('invisible');

    route = { kind: 'unknown_mention', available_names: ['Developer', 'Designer', 'Tester'] };
    fireEvent.keyDown(type('@Ana hi'), { key: 'Enter' });
    await screen.findByTestId('chat-message-cmg_note');
    expect(screen.queryByTestId('chat-reply-state')).toBeNull();
  });

  it('does not bring a sent message back as a draft when the drawer closed during the send', async () => {
    const client = fakeClient(notDispatched);
    let answerPost = (): void => {};
    client.postMessage.mockImplementation((_chatId, request) => new Promise((resolve) => { answerPost = (): void => { resolve(notDispatched(request)); }; }));
    const drafts: ChatDrafts = new Map();
    const drawer = <SessionChatDrawer sessionId={SESSION_ID} client={client} streamClient={null} drafts={drafts} onClose={() => {}} />;
    const first = render(drawer);
    await screen.findByTestId('chat-new-thread');
    fireEvent.keyDown(type('sent once'), { key: 'Enter' });
    await waitFor(() => { expect(client.postMessage).toHaveBeenCalledTimes(1); });
    first.unmount();
    expect(drafts.get(SESSION_ID)?.text).toBe('');
    // Reopened while the send is on its way: nothing to send twice; the feed shows it once stored.
    const second = render(drawer);
    await screen.findByTestId('chat-new-thread');
    expect(composer().value).toBe('');
    answerPost();
    await screen.findByTestId('chat-message-cmg_sent');
    expect(composer().value).toBe('');
    expect(screen.getByTestId('chat-send').hasAttribute('disabled')).toBe(true);
    second.unmount();
    render(drawer);
    await screen.findByTestId('chat-new-thread');
    expect(composer().value).toBe('');
  });

  it('gives a failed send back as the draft, to a drawer reopened during it as well, so nothing written is lost', async () => {
    const client = fakeClient(notDispatched);
    let failPost = (): void => {};
    client.postMessage.mockImplementation(() => new Promise((_resolve, reject) => { failPost = (): void => { reject(new Error('The daemon stopped.')); }; }));
    const drafts: ChatDrafts = new Map();
    const drawer = <SessionChatDrawer sessionId={SESSION_ID} client={client} streamClient={null} drafts={drafts} onClose={() => {}} />;
    const first = render(drawer);
    await screen.findByTestId('chat-new-thread');
    fireEvent.change(screen.getByTestId('chat-file-input'), { target: { files: [new File(['x'], 'notes.txt')] } });
    fireEvent.keyDown(type('lost?'), { key: 'Enter' });
    await waitFor(() => { expect(client.postMessage).toHaveBeenCalledTimes(1); });
    first.unmount();
    const second = render(drawer);
    await screen.findByTestId('chat-new-thread');
    type('and more');
    failPost();
    await waitFor(() => { expect(composer().value).toBe('lost?\nand more'); });
    expect(within(screen.getByTestId('chat-composer-files')).getByText('notes.txt')).toBeTruthy();
    expect(screen.getByTestId('chat-composer-notice').textContent).toBe('The message could not be sent.');
    second.unmount();
    expect(drafts.get(SESSION_ID)?.text).toBe('lost?\nand more');
    expect(drafts.get(SESSION_ID)?.pending ?? []).toHaveLength(0);
  });

  it('reopens a draft with the caret at its end and an open @ word without its list until the person types', async () => {
    const drafts: ChatDrafts = new Map([[SESSION_ID, { text: '@de', files: [] }]]);
    // jsdom already puts a caret at the end of a value React sets; a browser puts it at the start.
    const place = vi.spyOn(HTMLTextAreaElement.prototype, 'setSelectionRange');
    render(<SessionChatDrawer sessionId={SESSION_ID} client={fakeClient(notDispatched)} streamClient={null} drafts={drafts} onClose={() => {}} />);
    await screen.findByTestId('chat-new-thread');
    expect(place).toHaveBeenCalledWith(3, 3);
    expect([composer().selectionStart, composer().selectionEnd]).toEqual([3, 3]);
    expect(screen.queryByTestId('chat-mention-list')).toBeNull();
    type('@dev');
    expect(screen.getByTestId('chat-mention-list')).toBeTruthy();
  });

  it('c does not toggle the chat while the Keyboard setting has single keys off', () => {
    const onToggle = vi.fn();
    render(<SessionChatToggle open={false} onToggle={onToggle} />);
    window.localStorage.setItem(KEYBOARD_PREFS_STORAGE_KEY, JSON.stringify({ singleKeys: false }));
    fireEvent.keyDown(document.body, { key: 'c' });
    expect(onToggle).not.toHaveBeenCalled();
    window.localStorage.removeItem(KEYBOARD_PREFS_STORAGE_KEY);
    fireEvent.keyDown(document.body, { key: 'c' });
    expect(onToggle).toHaveBeenCalledTimes(1);
  });

  it('gives the focus back to the composer after New chat, attaching and removing a file; c on a drawer button is no shortcut', async () => {
    const onToggle = vi.fn();
    render(
      <>
        <SessionChatToggle open onToggle={onToggle} />
        <SessionChatDrawer sessionId={SESSION_ID} client={fakeClient(notDispatched)} streamClient={null} onClose={() => {}} />
      </>,
    );
    const newChat = await screen.findByTestId('chat-new-thread');
    newChat.focus();
    fireEvent.keyDown(newChat, { key: 'c' });
    expect(onToggle).not.toHaveBeenCalled();
    fireEvent.click(newChat);
    await waitFor(() => { expect(selectedThread()).toBe('cht_second'); });
    expect(document.activeElement).toBe(composer());

    screen.getByRole('button', { name: 'Attach files' }).focus();
    const name = 'a-file-name-long-enough-to-be-cut-in-its-chip.txt';
    fireEvent.change(screen.getByTestId('chat-file-input'), { target: { files: [new File(['x'], name)] } });
    expect(document.activeElement).toBe(composer());
    expect(within(screen.getByTestId('chat-composer-files')).getByText(name).title).toBe(name);

    const remove = screen.getByLabelText(`Remove ${name}`);
    expect(remove.className).toContain('focus-visible:ring-2');
    remove.focus();
    fireEvent.keyDown(remove, { key: 'c' });
    expect(onToggle).not.toHaveBeenCalled();
    fireEvent.click(remove);
    expect(screen.queryByTestId('chat-composer-files')).toBeNull();
    expect(document.activeElement).toBe(composer());

    // Send pressed with the pointer: disabled while it is on its way, it holds the focus no longer
    // (a browser drops it to the page; jsdom leaves it on the disabled button).
    type('Can it stay?');
    const sendButton = screen.getByTestId('chat-send');
    sendButton.focus();
    fireEvent.click(sendButton);
    expect(sendButton.hasAttribute('disabled')).toBe(true);
    await screen.findByTestId('chat-message-cmg_sent');
    await waitFor(() => { expect(document.activeElement).toBe(composer()); });
    fireEvent.keyDown(composer(), { key: 'C' });
    expect(onToggle).not.toHaveBeenCalled();
  });

  it('comes out from under the inspector: C closes it, shows the chat and puts the focus in the composer', async () => {
    const turn = makeTurn({ session_id: SESSION_ID });
    const invocation: InvocationRecord = {
      id: 'inv_1', run_id: 'run_1', node_id: 'agent-dev', agent_id: 'agt_dev', turn_id: turn.id, iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1, input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
    };
    render(
      <SessionWorkspace
        session={makeSession({ id: SESSION_ID, turns: [turn], active_turn_id: turn.id })} activeTab="turn" agents={[]} invocations={[invocation]}
        onChangeTab={() => {}} onBackToHome={() => {}} chatClient={fakeClient(notDispatched)} eventStreamClient={null}
      />,
    );
    const row = await screen.findByTestId('turn-invocation-row-inv_1');
    fireEvent.click(row);
    await screen.findByTestId('invocation-inspector-drawer');
    fireEvent.keyDown(document.body, { key: 'c' });
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();
    await screen.findByTestId('chat-new-thread');
    expect(document.activeElement).toBe(composer());
    expect(screen.getByTestId('session-chat-slot').className).toContain('[&>aside>header]:items-center');

    // With the chat open beneath it, the same: the inspector goes, the chat keeps its draft and the focus.
    type('half a thought');
    fireEvent.click(row);
    await screen.findByTestId('invocation-inspector-drawer');
    row.focus();
    fireEvent.keyDown(row, { key: 'c' });
    expect(screen.queryByTestId('invocation-inspector-drawer')).toBeNull();
    expect(document.activeElement).toBe(composer());
    expect(composer().value).toBe('half a thought');

    // A click on a message moves the focus to the chat's slot, not the page: `c` then is no shortcut.
    const slot = screen.getByTestId('session-chat-slot');
    expect(slot.getAttribute('tabindex')).toBe('-1');
    slot.focus();
    expect(document.activeElement).toBe(slot);
    fireEvent.keyDown(slot, { key: 'c' });
    expect(screen.getByTestId('session-chat-drawer')).toBeTruthy();
  });

  it('names who answers and who answered, each on one muted line, linking to Settings > Orchestrator', async () => {
    useAgentRosterStore.setState({ harnesses: [fakeHarness()] });
    const stored = [
      message('cmg_u'),
      message('cmg_o', { role: 'orchestrator', content: 'Two cards wait.', in_reply_to: 'cmg_u', attribution: { ...PLANNER, model_id: null } }),
      message('cmg_a', { role: 'agent', agent_node_id: 'agent-dev', content: 'Done.', attribution: { ...PLANNER, agent_name: 'Developer', harness_id: 'other_cli', harness_display_name: 'Other CLI', model_id: 'big-2' } }),
      message('cmg_n', { role: 'system', content: 'Paused.', attribution: PLANNER }),
    ];
    const { container } = await renderDrawer(fakeClient(notDispatched, [stored], { ...LISTING, responder: PLANNER }));
    const responder = await screen.findByTestId('chat-responder');
    // The model by its label in that CLI's descriptor; the CLI's own default by those words; an unknown model by its id.
    expect(responder.textContent).toBe('Replies from Planner · Fake CLI · Fast One');
    expect(responder.className).toContain('text-muted-foreground');
    expect(screen.getByTestId('session-chat-drawer').querySelector('header')?.textContent).toBe('Chat');
    expect((await screen.findByTestId('chat-attribution-cmg_o')).textContent).toBe('Planner · Fake CLI · default model');
    expect(screen.getByTestId('chat-attribution-cmg_a').textContent).toBe('Developer · Other CLI · big-2');
    expect(screen.getByTestId('chat-attribution-cmg_a').tagName).toBe('SPAN');
    // A person's message and a note carry no such line.
    expect(screen.queryAllByTestId(/^chat-attribution-/).map((el) => el.dataset['testid'])).toEqual(['chat-attribution-cmg_o', 'chat-attribution-cmg_a']);

    for (const link of ['chat-responder-link', 'chat-attribution-cmg_o']) {
      useNavigationStore.getState().resetNavigation();
      fireEvent.click(screen.getByTestId(link));
      expect(useNavigationStore.getState()).toMatchObject({ activePage: 'settings', settingsSectionId: 'orchestrator' });
    }
    expect(screen.queryByTestId('chat-responder-codex-note')).toBeNull();
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('shows the muted Codex sandbox and local MCP/plugin note under Replies from when Codex answers', async () => {
    const codexResponder: AgentAttribution = {
      agent_id: 'agt_chat',
      agent_name: 'Orchestrator',
      harness_id: 'Codex',
      harness_display_name: 'Codex',
      model_id: 'gpt-5.4',
    };
    const { container } = await renderDrawer(fakeClient(notDispatched, [], { ...LISTING, responder: codexResponder }));
    expect((await screen.findByTestId('chat-responder')).textContent).toBe('Replies from Orchestrator · Codex · gpt-5.4');
    const note = screen.getByTestId('chat-responder-codex-note');
    expect(note.textContent).toBe('Read-only shell sandbox; your local Codex MCP servers and plugins remain reachable.');
    expect(note.className).toContain('text-muted-foreground');
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('says in the YOLO controls of a session with a chat that switches are rules and the chat agent judges', () => {
    const view = (chat: boolean): ReactElement => (
      <SessionWorkspace session={makeSession({ id: SESSION_ID })} activeTab="summary" agents={[]} onChangeTab={() => {}} onBackToHome={() => {}} chatClient={chat ? fakeClient(notDispatched) : undefined} eventStreamClient={null} />
    );
    const { rerender } = render(view(true));
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    const help = within(screen.getByTestId('session-yolo-toggle-popover')).getByTestId('session-yolo-toggle-chat-help');
    expect(help.textContent).toMatch(/^Each switch is a fixed rule: .+ The agent that answers the chat uses its own judgment, and it never approves, merges, chooses cards or cancels for you\.$/);
    expect(help.textContent).not.toMatch(/coordinator|resume/i);
    rerender(view(false));
    expect(screen.queryByTestId('session-yolo-toggle-chat-help')).toBeNull();
  });

  it('shows what the chat agent spent as one Usage row, and no row for a session whose chat never answered', async () => {
    const starter = createStarterAgents(1)[0];
    if (starter === undefined) throw new Error('a starter agent ships');
    useAgentRosterStore.setState({ agents: [{ ...starter, id: 'agt_chat', name: 'Planner' }] });
    const run = (id: string, nodeId: string): InvocationRecord => ({
      id, run_id: `run_${id}`, node_id: nodeId, agent_id: 'agt_chat', iteration: 0, is_demo: false, succeeded: true, started_at_utc_ms: 1,
      duration_ms: 4_000, input_tokens: 1_200, output_tokens: 300, incomplete_metrics: false, kind: 'consult', session_id: SESSION_ID,
    });
    let stored: InvocationRecord[] = [run('inv_1', COORDINATOR_NODE_ID), run('inv_2', COORDINATOR_NODE_ID), run('inv_3', 'agent-dev')];
    const listSessionInvocations = vi.fn(() => Promise.resolve(stored));
    const spec003Client = { ...createSpec003ApiClient('http://daemon.test'), listAttention: vi.fn(() => Promise.resolve({ items: [], notices: [], activity: [] })), listSessionInvocations };
    const view = (id: string): ReactElement => (
      <SessionWorkspace session={makeSession({ id })} activeTab="usage" agents={[]} spec003Client={spec003Client} apiBaseUrl="http://daemon.test" onChangeTab={() => {}} onBackToHome={() => {}} />
    );
    const { rerender, container } = render(view(SESSION_ID));
    const row = (await screen.findByText('Planner')).closest('tr');
    expect(listSessionInvocations).toHaveBeenCalledWith(SESSION_ID);
    const cells = Array.from(row?.querySelectorAll('td') ?? []).map((td) => td.textContent);
    // Work, answers, input, output, cached, time, average: the two replies only.
    expect(cells.slice(1, 8)).toEqual(['0', '2', '2,400', '600', '0', '8 s', '4 s']);
    expect(row?.closest('tbody')?.className).toContain('tabular-nums');
    expect(screen.getAllByRole('row')).toHaveLength(2);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);

    stored = [run('inv_3', 'agent-dev')];
    rerender(view('ses_quiet'));
    expect(await screen.findByText('Nothing has run in this session yet.')).toBeTruthy();
    expect(screen.queryByText('Planner')).toBeNull();
  });

  it('opens beside the session views from the header, stays across every view, C toggles only when nobody types and off a diff line, and closing keeps the draft', async () => {
    const client = fakeClient(notDispatched);
    function Harness(): ReactElement {
      const [tab, setTab] = useState<SessionViewTab>('summary');
      return <SessionWorkspace session={makeSession({ id: SESSION_ID })} activeTab={tab} agents={[]} onChangeTab={setTab} onBackToHome={() => {}} chatClient={client} eventStreamClient={null} />;
    }
    render(<Harness />);
    fireEvent.click(screen.getByTestId('session-chat-toggle'));
    const slot = await screen.findByTestId('session-chat-slot');
    expect(slot.className).toContain('max-xl:fixed');
    expect(slot.previousElementSibling?.getAttribute('data-testid')).toBe('session-view-region');
    // Every view the session offers (Board only comes with cards).
    const tabs = within(screen.getByTestId('session-menu-tabs')).getAllByRole('button');
    expect(tabs.length).toBeGreaterThanOrEqual(8);
    for (const tab of tabs) {
      fireEvent.click(tab);
      expect(await screen.findByTestId('session-chat-drawer')).toBeTruthy();
      expect(tab.getAttribute('aria-current')).toBe('page');
    }
    fireEvent.keyDown(composer(), { key: 'c' });
    expect(screen.getByTestId('session-chat-drawer')).toBeTruthy();
    // `c` on a line of a diff comments on it: the chat leaves that key alone.
    const line = document.createElement('div');
    line.setAttribute('data-diff-new-line', '3');
    line.tabIndex = 0;
    document.body.append(line);
    fireEvent.keyDown(line, { key: 'c' });
    expect(screen.getByTestId('session-chat-drawer')).toBeTruthy();
    line.remove();

    type('half a thought');
    fireEvent.change(screen.getByTestId('chat-file-input'), { target: { files: [new File(['x'], 'notes.txt')] } });
    fireEvent.keyDown(document.body, { key: 'c' });
    expect(screen.queryByTestId('session-chat-drawer')).toBeNull();
    expect(useChatStore.getState().sessions[SESSION_ID]).toBeUndefined();
    const toggle = screen.getByTestId('session-chat-toggle');
    expect(document.activeElement).toBe(toggle);

    fireEvent.click(toggle);
    await screen.findByTestId('session-chat-drawer');
    expect(composer().value).toBe('half a thought');
    expect(within(screen.getByTestId('chat-composer-files')).getByText('notes.txt')).toBeTruthy();
    fireEvent.keyDown(composer(), { key: 'Escape' });
    expect(screen.queryByTestId('session-chat-drawer')).toBeNull();
    expect(document.activeElement).toBe(toggle);
  });
});

describe('Session chat drawer in Spanish (LANGUAGE-08)', () => {
  it('words its chrome in Spanish and keeps the messages and names as written', async () => {
    setLocale('es');
    try {
      const stored = [[message('cmg_1', { content: 'Ship the plot first.' }), message('cmg_2', { role: 'agent', agent_node_id: 'agent-dev', content: 'Done: the plot renders.' })]];
      await renderDrawer(fakeClient(notDispatched, stored));
      await screen.findByText('Done: the plot renders.');
      const cases: readonly (readonly [string | null, string])[] = [
        [screen.getByTestId('chat-new-thread').getAttribute('aria-label'), 'Nuevo chat'],
        [composer().getAttribute('placeholder'), 'Escribe un mensaje. Empieza con @ para preguntar a un agente.'],
        [screen.getByTestId('chat-feed').getAttribute('aria-label'), 'Mensajes'],
        [within(screen.getByTestId('chat-message-cmg_1')).getByText('Tú').textContent, 'Tú'],
        [within(screen.getByTestId('chat-message-cmg_2')).getByText('Developer').textContent, 'Developer'],
        [screen.getByText('Ship the plot first.').textContent, 'Ship the plot first.'],
      ];
      for (const [written, expected] of cases) expect(written).toBe(expected);
      type('x'.repeat(41));
      fireEvent.click(screen.getByTestId('chat-send'));
      expect(await screen.findByText('Un mensaje admite como máximo 40 caracteres.')).toBeTruthy();
    } finally {
      setLocale(null);
    }
  });
});

import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessage, ChatThread, PostChatMessageRequest, PostChatMessageResponse, SessionChatsResponse, SessionViewTab } from '@prometheon/contracts';
import { useChatStore } from '@prometheon/domain';
import type { ChatApiClient, DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { SessionChatDrawer } from './SessionChatDrawer';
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

function fakeClient(answer: (request: PostChatMessageRequest) => PostChatMessageResponse, stored: readonly ChatMessage[][] = []) {
  let lists = 0;
  return {
    listChats: vi.fn(() => Promise.resolve(LISTING)),
    createChat: vi.fn((sessionId: string) => Promise.resolve<ChatThread>({ id: 'cht_second', session_id: sessionId, title: 'Chat 2', is_default: false, created_at_utc_ms: 2 })),
    listMessages: vi.fn(() => { lists += 1; return Promise.resolve({ messages: stored[lists - 1] ?? [] }); }),
    postMessage: vi.fn((_chatId: string, request: PostChatMessageRequest) => Promise.resolve(answer(request))),
  } satisfies ChatApiClient;
}

const notDispatched = (request: PostChatMessageRequest): PostChatMessageResponse =>
  ({ message: message('cmg_sent', { content: request.content }), route: { kind: 'default_responder' }, dispatched: false });

function fakeStream(): { readonly client: EventStreamClient; readonly isOpen: () => boolean; readonly emit: (m: ChatMessage) => void } {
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
  return { client, isOpen: () => listener !== null, emit };
}

async function renderDrawer(client: ChatApiClient, stream: EventStreamClient | null = null) {
  const onClose = vi.fn();
  const view = render(<div style={{ width: 1440, height: 900 }}><SessionChatDrawer sessionId={SESSION_ID} client={client} streamClient={stream} onClose={onClose} /></div>);
  await screen.findByTestId('chat-thread-switcher');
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
  useChatStore.setState({ sessions: {}, threads: {} });
});

describe('Session chat drawer (1440x900)', () => {
  it('opens on the default thread at 384px with the composer focused, and starts another thread', async () => {
    const client = fakeClient(notDispatched);
    const { container } = await renderDrawer(client);
    expect(screen.getByTestId('session-chat-drawer').style.width).toBe('384px');
    expect(selectedThread()).toBe(DEFAULT_ID);
    expect(document.activeElement).toBe(composer());
    expect(await screen.findByText('No messages yet.')).toBeTruthy();

    const newThread = within(screen.getByTestId('chat-thread-switcher')).getByText('New conversation');
    fireEvent.change(screen.getByTestId('chat-thread-switcher'), { target: { value: newThread.getAttribute('value') } });
    await waitFor(() => { expect(selectedThread()).toBe('cht_second'); });
    expect(client.createChat).toHaveBeenCalledWith(SESSION_ID, {});
    expect(within(screen.getByTestId('chat-thread-switcher')).getByText('Chat 2')).toBeTruthy();
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('counts characters as the daemon does and refuses what is over the listed limits', async () => {
    const client = fakeClient(notDispatched);
    await renderDrawer(client);
    type('a'.repeat(35));
    expect(screen.queryByTestId('chat-char-count')).toBeNull();
    type('😀'.repeat(37));
    const counter = screen.getByTestId('chat-char-count');
    expect(counter.textContent).toBe('37 / 40');
    expect(counter.className).toContain('tabular-nums');
    fireEvent.keyDown(type('a'.repeat(41)), { key: 'Enter' });
    expect(screen.getByTestId('chat-composer-notice').textContent).toBe('A message can hold at most 40 characters.');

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
    fireEvent.click(screen.getByTestId('chat-send'));
    await waitFor(() => { expect(client.postMessage).toHaveBeenCalledTimes(1); });
    const sent = client.postMessage.mock.calls[0]?.[1];
    expect(sent?.content).toBe('see the files');
    expect(sent?.attachments?.map((a) => [a.name, a.kind, a.path.startsWith('data:')])).toEqual([['shot.png', 'Image', true], ['a.txt', 'Text', true]]);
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
    stream.emit(message('cmg_2', { role: 'agent', agent_node_id: 'agent-dev', content: 'On it.', in_reply_to: 'cmg_1' }));
    stream.emit(message('cmg_3', { role: 'orchestrator', content: 'Noted.' }));
    stream.emit(message('cmg_4', { role: 'system', content: 'Paused session' }));
    const items = ['cmg_1', 'cmg_2', 'cmg_3', 'cmg_4'].map((id) => screen.getByTestId(`chat-message-${id}`));
    expect(items.map((el) => el.getAttribute('data-role'))).toEqual(['user', 'agent', 'orchestrator', 'system']);
    expect(items.map((el) => el.textContent?.split(/\d/)[0])).toEqual(['You', 'Developer', 'Orchestrator', 'Note Paused session']);
    expect(new Set(items.map((el) => el.className)).size).toBe(4);
    expect(items[0]?.querySelector('time')?.className).toContain('tabular-nums');
    expect(screen.queryByTestId('chat-reply-state')).toBeNull();

    unmount();
    expect(stream.isOpen()).toBe(false);
    expect(useChatStore.getState().sessions[SESSION_ID]).toBeUndefined();
  });

  it('says once in plain words that nobody will reply, and lets the note answer an unknown mention', async () => {
    const note = message('cmg_note', { role: 'system', content: 'Nobody here is called Ana. You can ask Developer, Designer, Tester.', in_reply_to: 'cmg_sent' });
    let route: PostChatMessageResponse['route'] = { kind: 'default_responder' };
    const client = fakeClient((request) => ({ ...notDispatched(request), route }), [[], [message('cmg_sent'), note]]);
    await renderDrawer(client);
    fireEvent.keyDown(type('anyone?'), { key: 'Enter' });
    expect((await screen.findByTestId('chat-reply-state')).textContent).toBe('No one is set to reply in this session yet.');
    expect(screen.queryByText('Waiting for a reply…')).toBeNull();

    route = { kind: 'unknown_mention', available_names: ['Developer', 'Designer', 'Tester'] };
    fireEvent.keyDown(type('@Ana hi'), { key: 'Enter' });
    await screen.findByTestId('chat-message-cmg_note');
    expect(screen.queryByTestId('chat-reply-state')).toBeNull();
  });

  it('opens beside the session views from the header, stays across every view, and C toggles only when nobody types', async () => {
    const client = fakeClient(notDispatched);
    function Harness(): ReactElement {
      const [tab, setTab] = useState<SessionViewTab>('summary');
      return <SessionWorkspace session={makeSession({ id: SESSION_ID })} activeTab={tab} agents={[]} onChangeTab={setTab} onBackToHome={() => {}} chatClient={client} eventStreamClient={null} />;
    }
    render(<Harness />);
    fireEvent.click(screen.getByTestId('session-chat-toggle'));
    const slot = await screen.findByTestId('session-chat-slot');
    expect(slot.className).toContain('max-xl:fixed');
    expect(slot.previousElementSibling?.tagName).toBe('MAIN');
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
    fireEvent.keyDown(document.body, { key: 'c' });
    expect(screen.queryByTestId('session-chat-drawer')).toBeNull();
    expect(useChatStore.getState().sessions[SESSION_ID]).toBeUndefined();
  });
});

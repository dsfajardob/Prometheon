import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  ChatId, ChatMessage, ChatMessageId, ChatThread, CreateChatThreadRequest, PostChatMessageRequest,
  PostChatMessageResponse, SessionChatsResponse, SessionId,
} from '@prometheon/contracts';
import { parseChatMessage, type ChatApiClient } from './chatApiClient';
import type { DurableEventFrame } from './eventStreamClient';

/** The chat of one open session view. */
export interface ChatSessionState {
  /**
   * `GET /api/sessions/{id}/chats` as the daemon answered it (threads, mention targets, default
   * responder, limits), with the threads opened here since appended. Null until the first answer.
   */
  readonly listing: SessionChatsResponse | null;
  readonly loading: boolean;
  readonly error: string | null;
}

/** One thread of an open session. */
export interface ChatThreadState {
  readonly sessionId: SessionId;
  /** The thread's messages in the store's order (`seq`) when they all carry it, else as they arrived here; each id once. */
  readonly messages: readonly ChatMessage[];
  /** False until the thread's stored messages were listed (a new thread starts listed and empty). */
  readonly loaded: boolean;
  /** Messages sent from here whose POST answered `dispatched: true` and that no reply names yet. */
  readonly awaitingReply: readonly ChatMessageId[];
}

export interface ChatStoreData {
  readonly sessions: Readonly<Record<SessionId, ChatSessionState>>;
  readonly threads: Readonly<Record<ChatId, ChatThreadState>>;
}

/** The part of a session stream frame the chat reads. */
export type ChatEventFrame = Pick<DurableEventFrame, 'stream' | 'eventType' | 'event'>;

export interface ChatStoreState extends ChatStoreData {
  /** Lists the session's threads; its threads are then known to the store. */
  readonly openSession: (client: ChatApiClient, sessionId: SessionId) => Promise<void>;
  readonly createThread: (client: ChatApiClient, sessionId: SessionId, request: CreateChatThreadRequest) => Promise<ChatThread | null>;
  readonly loadMessages: (client: ChatApiClient, chatId: ChatId) => Promise<void>;
  /** Posts to a thread the store knows; null when it does not or the POST failed (see the session's `error`). */
  readonly sendMessage: (client: ChatApiClient, chatId: ChatId, request: PostChatMessageRequest) => Promise<PostChatMessageResponse | null>;
  /** Takes a frame of the session stream: a `chat_message` of a known thread is merged, anything else is ignored. */
  readonly applyFrame: (frame: ChatEventFrame) => void;
  /**
   * Marks the session's threads as not listed, keeping what they hold: after the stream lagged
   * they may miss messages, so each is read again when it is next shown.
   */
  readonly markStale: (sessionId: SessionId) => void;
  /** Forgets the session and its threads. */
  readonly closeSession: (sessionId: SessionId) => void;
}

const EMPTY_MESSAGES: readonly ChatMessage[] = Object.freeze([]);

function formatError(err: unknown): string {
  return err instanceof Error ? err.message : 'An unexpected error occurred.';
}

function emptyThread(sessionId: SessionId, loaded: boolean): ChatThreadState {
  return { sessionId, messages: EMPTY_MESSAGES, loaded, awaitingReply: [] };
}

/**
 * `base` and each message of `incoming` whose id it does not hold yet, in the store's order when
 * every one carries its `seq`, else `base` first and the new ones after it as they came.
 */
function mergeMessages(base: readonly ChatMessage[], incoming: readonly ChatMessage[]): readonly ChatMessage[] {
  const seen = new Set(base.map((m) => m.id));
  const added: ChatMessage[] = [];
  for (const message of incoming) {
    if (!seen.has(message.id)) {
      seen.add(message.id);
      added.push(message);
    }
  }
  if (added.length === 0) return base;
  const merged = [...base, ...added];
  return merged.every((m) => m.seq != null) ? merged.sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0)) : merged;
}

/** The thread holding `messages`; a message that answers one being waited on ends that wait. */
function settle(thread: ChatThreadState, messages: readonly ChatMessage[], loaded: boolean): ChatThreadState {
  if (messages === thread.messages && loaded === thread.loaded) return thread;
  const replied = new Set(messages.map((m) => m.in_reply_to));
  const awaitingReply = thread.awaitingReply.filter((id) => !replied.has(id));
  return {
    ...thread,
    messages,
    loaded,
    awaitingReply: awaitingReply.length === thread.awaitingReply.length ? thread.awaitingReply : awaitingReply,
  };
}

/** The message of a live `chat_message` event, or null for another event or a malformed one. */
function chatMessageOfFrame(frame: ChatEventFrame): ChatMessage | null {
  if (frame.stream !== 'session' || frame.eventType !== 'chat_message') return null;
  try {
    return parseChatMessage(frame.event['message'], 'chat_message.message');
  } catch {
    return null;
  }
}

export function createChatStore(): UseBoundStore<StoreApi<ChatStoreState>> {
  return create<ChatStoreState>((set, get) => {
    const patchSession = (sessionId: SessionId, patch: Partial<ChatSessionState>): void => {
      set((state) => {
        const current = state.sessions[sessionId];
        return current === undefined ? state : { sessions: { ...state.sessions, [sessionId]: { ...current, ...patch } } };
      });
    };
    const updateThread = (chatId: ChatId, update: (thread: ChatThreadState) => ChatThreadState): void => {
      set((state) => {
        const thread = state.threads[chatId];
        if (thread === undefined) return state;
        const next = update(thread);
        return next === thread ? state : { threads: { ...state.threads, [chatId]: next } };
      });
    };

    return {
      sessions: {},
      threads: {},

      openSession: async (client, sessionId) => {
        set((state) => ({
          sessions: { ...state.sessions, [sessionId]: { listing: state.sessions[sessionId]?.listing ?? null, loading: true, error: null } },
        }));
        try {
          const listing = await client.listChats(sessionId);
          set((state) => {
            if (state.sessions[sessionId] === undefined) return state;
            const threads = { ...state.threads };
            for (const chat of listing.chats) threads[chat.id] ??= emptyThread(sessionId, false);
            return { sessions: { ...state.sessions, [sessionId]: { listing, loading: false, error: null } }, threads };
          });
        } catch (err: unknown) {
          patchSession(sessionId, { loading: false, error: formatError(err) });
        }
      },

      createThread: async (client, sessionId, request) => {
        if (get().sessions[sessionId] === undefined) return null;
        patchSession(sessionId, { error: null });
        try {
          const thread = await client.createChat(sessionId, request);
          set((state) => {
            const session = state.sessions[sessionId];
            if (session === undefined) return state;
            const listing = session.listing === null
              ? null
              : { ...session.listing, chats: [...session.listing.chats.filter((c) => c.id !== thread.id), thread] };
            return {
              sessions: { ...state.sessions, [sessionId]: { ...session, listing } },
              threads: { ...state.threads, [thread.id]: state.threads[thread.id] ?? emptyThread(sessionId, true) },
            };
          });
          return thread;
        } catch (err: unknown) {
          patchSession(sessionId, { error: formatError(err) });
          return null;
        }
      },

      loadMessages: async (client, chatId) => {
        const sessionId = get().threads[chatId]?.sessionId;
        if (sessionId === undefined) return;
        try {
          const { messages } = await client.listMessages(chatId);
          // Stored order first; what arrived live and is not stored in that answer yet follows it.
          updateThread(chatId, (thread) => settle(thread, mergeMessages(messages, thread.messages), true));
        } catch (err: unknown) {
          patchSession(sessionId, { error: formatError(err) });
        }
      },

      sendMessage: async (client, chatId, request) => {
        const sessionId = get().threads[chatId]?.sessionId;
        if (sessionId === undefined) return null;
        patchSession(sessionId, { error: null });
        try {
          const answer = await client.postMessage(chatId, request);
          const sentId = answer.message.id;
          updateThread(chatId, (thread) => {
            const next = settle(thread, mergeMessages(thread.messages, [answer.message]), thread.loaded);
            // A reply may have arrived on the stream before this answer: then nothing is awaited.
            const waits = answer.dispatched
              && !next.messages.some((m) => m.in_reply_to === sentId)
              && !next.awaitingReply.includes(sentId);
            return waits ? { ...next, awaitingReply: [...next.awaitingReply, sentId] } : next;
          });
          return answer;
        } catch (err: unknown) {
          patchSession(sessionId, { error: formatError(err) });
          return null;
        }
      },

      applyFrame: (frame) => {
        const message = chatMessageOfFrame(frame);
        if (message === null) return;
        updateThread(message.chat_id, (thread) => settle(thread, mergeMessages(thread.messages, [message]), thread.loaded));
      },

      markStale: (sessionId) => {
        set((state) => ({
          threads: Object.fromEntries(Object.entries(state.threads).map(([id, thread]) => [
            id, thread.sessionId === sessionId && thread.loaded ? { ...thread, loaded: false } : thread,
          ])),
        }));
      },

      closeSession: (sessionId) => {
        set((state) => ({
          sessions: Object.fromEntries(Object.entries(state.sessions).filter(([id]) => id !== sessionId)),
          threads: Object.fromEntries(Object.entries(state.threads).filter(([, thread]) => thread.sessionId !== sessionId)),
        }));
      },
    };
  });
}

export const useChatStore: UseBoundStore<StoreApi<ChatStoreState>> = createChatStore();

export function selectChatSession(sessionId: SessionId): (state: ChatStoreState) => ChatSessionState | undefined {
  return (state: ChatStoreState): ChatSessionState | undefined => state.sessions[sessionId];
}

export function selectChatThread(chatId: ChatId): (state: ChatStoreState) => ChatThreadState | undefined {
  return (state: ChatStoreState): ChatThreadState | undefined => state.threads[chatId];
}

export function selectChatMessages(chatId: ChatId): (state: ChatStoreState) => readonly ChatMessage[] {
  return (state: ChatStoreState): readonly ChatMessage[] => state.threads[chatId]?.messages ?? EMPTY_MESSAGES;
}

/** Whether a reply to this sent message is still awaited. */
export function selectIsAwaitingReply(chatId: ChatId, messageId: ChatMessageId): (state: ChatStoreState) => boolean {
  return (state: ChatStoreState): boolean => state.threads[chatId]?.awaitingReply.includes(messageId) ?? false;
}

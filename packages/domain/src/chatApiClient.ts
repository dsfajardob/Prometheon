import type {
  AgentAttribution, ChatId, ChatLimits, ChatMentionTarget, ChatMessage, ChatMessagesResponse, ChatRole, ChatRoute,
  ChatThread, CreateChatThreadRequest, PostChatMessageRequest, PostChatMessageResponse,
  SessionChatsResponse, SessionId,
} from '@prometheon/contracts';
import {
  expectArray, expectBoolean, expectNullableNumber, expectNullableString, expectNumber, expectRecord, expectString,
  expectStringArray, fetchJson, isRecord, normalizeBaseUrl,
} from './wireHelpers';

/** The session chat routes: a session's threads, one more thread, a thread's messages, a new message. */
export interface ChatApiClient {
  readonly listChats: (sessionId: SessionId) => Promise<SessionChatsResponse>;
  readonly createChat: (sessionId: SessionId, request: CreateChatThreadRequest) => Promise<ChatThread>;
  readonly listMessages: (chatId: ChatId) => Promise<ChatMessagesResponse>;
  readonly postMessage: (chatId: ChatId, request: PostChatMessageRequest) => Promise<PostChatMessageResponse>;
}

const CHAT_ROLES: readonly ChatRole[] = ['user', 'orchestrator', 'agent', 'system'];

function parseChatRole(value: unknown, field: string): ChatRole {
  const found = CHAT_ROLES.find((role) => role === value);
  if (found === undefined) {
    throw new Error(`${field} must be a chat role`);
  }
  return found;
}

/**
 * Who wrote a message or answers a thread. Shown, never acted on: a missing or malformed value
 * reads as absent (an older daemon, a record stored before attributions), never as an error.
 */
function parseAttribution(value: unknown): AgentAttribution | undefined {
  if (!isRecord(value)) return undefined;
  const { agent_id, agent_name, harness_id, harness_display_name, model_id } = value;
  if (typeof agent_id !== 'string' || typeof agent_name !== 'string' || typeof harness_id !== 'string' || typeof harness_display_name !== 'string') return undefined;
  if (model_id !== undefined && model_id !== null && typeof model_id !== 'string') return undefined;
  return { agent_id, agent_name, harness_id, harness_display_name, ...(typeof model_id === 'string' ? { model_id } : {}) };
}

export function parseChatThread(value: unknown, field: string = 'ChatThread'): ChatThread {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    title: expectString(rec['title'], `${field}.title`),
    is_default: expectBoolean(rec['is_default'], `${field}.is_default`),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
  };
}

/** Parses one message of a thread: an answer of the chat routes or the `message` of a live `chat_message` event. */
export function parseChatMessage(value: unknown, field: string = 'ChatMessage'): ChatMessage {
  const rec = expectRecord(value, field);
  const opt = (key: string): string | null => expectNullableString(rec[key], `${field}.${key}`);
  const attribution = parseAttribution(rec['attribution']);
  return {
    id: expectString(rec['id'], `${field}.id`),
    chat_id: expectString(rec['chat_id'], `${field}.chat_id`),
    role: parseChatRole(rec['role'], `${field}.role`),
    ...(rec['agent_node_id'] !== undefined ? { agent_node_id: opt('agent_node_id') } : {}),
    content: expectString(rec['content'], `${field}.content`),
    attachment_ids: expectStringArray(rec['attachment_ids'], `${field}.attachment_ids`),
    ...(rec['in_reply_to'] !== undefined ? { in_reply_to: opt('in_reply_to') } : {}),
    ...(rec['invocation_id'] !== undefined ? { invocation_id: opt('invocation_id') } : {}),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    ...(rec['seq'] !== undefined ? { seq: expectNullableNumber(rec['seq'], `${field}.seq`) } : {}),
    ...(attribution !== undefined ? { attribution } : {}),
  };
}

function parseChatMentionTarget(value: unknown, field: string): ChatMentionTarget {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    name: expectString(rec['name'], `${field}.name`),
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
  };
}

function parseChatLimits(value: unknown, field: string): ChatLimits {
  const rec = expectRecord(value, field);
  return {
    max_chars: expectNumber(rec['max_chars'], `${field}.max_chars`),
    max_attachments: expectNumber(rec['max_attachments'], `${field}.max_attachments`),
    max_attachment_bytes: expectNumber(rec['max_attachment_bytes'], `${field}.max_attachment_bytes`),
  };
}

function parseChatRoute(value: unknown, field: string): ChatRoute {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['kind'], `${field}.kind`);
  switch (kind) {
    case 'direct_consult':
      return {
        kind: 'direct_consult',
        node_id: expectString(rec['node_id'], `${field}.node_id`),
        agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
        question: expectString(rec['question'], `${field}.question`),
      };
    case 'unknown_mention':
      return { kind: 'unknown_mention', available_names: expectStringArray(rec['available_names'], `${field}.available_names`) };
    case 'default_responder':
      return {
        kind: 'default_responder',
        ...(rec['agent_id'] !== undefined ? { agent_id: expectNullableString(rec['agent_id'], `${field}.agent_id`) } : {}),
      };
    default:
      throw new Error(`${field}.kind must be a chat route, got ${kind}`);
  }
}

function parseMessageList(value: unknown, field: string): ChatMessage[] {
  return expectArray(value, field).map((item, index) => parseChatMessage(item, `${field}[${String(index)}]`));
}

export function parseSessionChatsResponse(value: unknown, field: string = 'SessionChatsResponse'): SessionChatsResponse {
  const rec = expectRecord(value, field);
  const responder = rec['default_responder_agent_id'];
  const answers = parseAttribution(rec['responder']);
  return {
    chats: expectArray(rec['chats'], `${field}.chats`).map((item, index) => parseChatThread(item, `${field}.chats[${String(index)}]`)),
    mention_targets: expectArray(rec['mention_targets'], `${field}.mention_targets`)
      .map((item, index) => parseChatMentionTarget(item, `${field}.mention_targets[${String(index)}]`)),
    ...(responder !== undefined ? { default_responder_agent_id: expectNullableString(responder, `${field}.default_responder_agent_id`) } : {}),
    limits: parseChatLimits(rec['limits'], `${field}.limits`),
    ...(answers !== undefined ? { responder: answers } : {}),
  };
}

export function parsePostChatMessageResponse(value: unknown, field: string = 'PostChatMessageResponse'): PostChatMessageResponse {
  const rec = expectRecord(value, field);
  return {
    message: parseChatMessage(rec['message'], `${field}.message`),
    route: parseChatRoute(rec['route'], `${field}.route`),
    dispatched: expectBoolean(rec['dispatched'], `${field}.dispatched`),
  };
}

const JSON_HEADERS: Record<string, string> = { 'Content-Type': 'application/json' };

export function createChatApiClient(baseUrl: string): ChatApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const chatsUrl = (sessionId: SessionId): string => `${base}/api/sessions/${encodeURIComponent(sessionId)}/chats`;
  const messagesUrl = (chatId: ChatId): string => `${base}/api/chats/${encodeURIComponent(chatId)}/messages`;
  return {
    listChats: (sessionId) => fetchJson(chatsUrl(sessionId), { method: 'GET' }, (raw) => parseSessionChatsResponse(raw)),
    createChat: (sessionId, request) =>
      fetchJson(chatsUrl(sessionId), { method: 'POST', headers: JSON_HEADERS, body: JSON.stringify(request) }, (raw) => parseChatThread(raw)),
    listMessages: (chatId) =>
      fetchJson(messagesUrl(chatId), { method: 'GET' }, (raw) => ({
        messages: parseMessageList(expectRecord(raw, 'ChatMessagesResponse')['messages'], 'ChatMessagesResponse.messages'),
      })),
    postMessage: (chatId, request) =>
      fetchJson(messagesUrl(chatId), { method: 'POST', headers: JSON_HEADERS, body: JSON.stringify(request) }, (raw) => parsePostChatMessageResponse(raw)),
  };
}

import type {
  AgentMessageRecord, CardId, ConversationRecord, SessionId, TurnId,
} from '@prometheon/contracts';
import {
  expectArray, expectNullableString, expectNumber, expectRecord, expectString, fetchJson, normalizeBaseUrl,
} from './wireHelpers';

/** Which consultations to read: those of a session, narrowed to one turn or one card. */
export interface ConversationsQuery {
  readonly sessionId: SessionId;
  readonly turnId?: TurnId | undefined;
  readonly cardId?: CardId | undefined;
}

/** What `GET /api/conversations` answers: the talk-line conversations and their messages. */
export interface ConversationsListing {
  readonly conversations: readonly ConversationRecord[];
  readonly messages: readonly AgentMessageRecord[];
}

/** Reads the consultations agents held along talk lines. */
export interface ConversationsApiClient {
  readonly listConversations: (query: ConversationsQuery) => Promise<ConversationsListing>;
}

export function parseConversationRecord(value: unknown, field: string): ConversationRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const num = (key: string): number => expectNumber(rec[key], `${field}.${key}`);
  const sessionId = expectNullableString(rec['session_id'], `${field}.session_id`);
  const stepId = expectNullableString(rec['step_id'], `${field}.step_id`);
  const fromAgent = expectNullableString(rec['from_agent_id'], `${field}.from_agent_id`);
  const toAgent = expectNullableString(rec['to_agent_id'], `${field}.to_agent_id`);
  return {
    id: str('id'),
    run_id: str('run_id'),
    ...(sessionId !== null ? { session_id: sessionId } : {}),
    talk_line_id: str('talk_line_id'),
    ...(stepId !== null ? { step_id: stepId } : {}),
    from_node: str('from_node'),
    to_node: str('to_node'),
    ...(fromAgent !== null ? { from_agent_id: fromAgent } : {}),
    ...(toAgent !== null ? { to_agent_id: toAgent } : {}),
    max_messages: num('max_messages'),
    used: num('used'),
    created_at_utc_ms: num('created_at_utc_ms'),
  };
}

export function parseAgentMessageRecord(value: unknown, field: string): AgentMessageRecord {
  const rec = expectRecord(value, field);
  const str = (key: string): string => expectString(rec[key], `${field}.${key}`);
  const kind = rec['kind'];
  if (kind !== 'question' && kind !== 'answer') {
    throw new Error(`${field}.kind must be question or answer`);
  }
  const invocationId = expectNullableString(rec['invocation_id'], `${field}.invocation_id`);
  return {
    id: str('id'),
    conversation_id: str('conversation_id'),
    thread_id: str('thread_id'),
    sender: str('sender'),
    recipient: str('recipient'),
    kind,
    content: str('content'),
    ...(invocationId !== null ? { invocation_id: invocationId } : {}),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
  };
}

export function parseConversationsListing(raw: unknown): ConversationsListing {
  const rec = expectRecord(raw, 'conversations_listing');
  return {
    conversations: expectArray(rec['conversations'], 'conversations')
      .map((item, i) => parseConversationRecord(item, `conversations[${String(i)}]`)),
    messages: (rec['messages'] == null ? [] : expectArray(rec['messages'], 'messages'))
      .map((item, i) => parseAgentMessageRecord(item, `messages[${String(i)}]`)),
  };
}

export function createConversationsApiClient(baseUrl: string): ConversationsApiClient {
  const base = normalizeBaseUrl(baseUrl);
  return {
    listConversations: (query) => {
      const params = new URLSearchParams({ session_id: query.sessionId });
      if (query.turnId !== undefined) params.set('turn_id', query.turnId);
      if (query.cardId !== undefined) params.set('card_id', query.cardId);
      return fetchJson(`${base}/api/conversations?${params.toString()}`, { method: 'GET' }, parseConversationsListing);
    },
  };
}
